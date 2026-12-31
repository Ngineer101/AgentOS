#!/usr/bin/env bash
# Local release pipeline for AgentOS: builds release artifacts on your own
# machine(s) and publishes them to GitHub Releases via `gh` (never touches
# GitHub Actions).
#
# Examples:
#   scripts/release.sh --version v0.2.0 --dry-run
#   scripts/release.sh --version v0.2.0
#   scripts/release.sh --version v0.2.0 --targets linux-x86_64,linux-aarch64,darwin-arm64,relay
#   scripts/release.sh --version v0.2.0 --publish
#
# Multi-machine workflow (e.g. Linux desktop + Mac):
#   1. On Linux: scripts/release.sh --version v0.2.0 --targets linux-x86_64,relay
#   2. On Mac:   scripts/release.sh --version v0.2.0 --targets darwin-arm64 --publish
#   (Both runs upload into the same draft release and merge SHA256SUMS.txt.)
#
# Single-machine workflow (Apple Silicon Mac with Docker / OrbStack):
#   scripts/release.sh --version v0.2.0 --targets darwin-arm64,linux-x86_64,linux-aarch64,relay --publish
#
# Options:
#   --version <vX.Y.Z>          Release tag (required, e.g. v0.2.0)
#   --targets <list>            Comma-separated: linux-x86_64, linux-aarch64, darwin-arm64, relay
#                               (default: current OS target + relay)
#   --repo <owner/name>         GitHub repo (default: Ngineer101/AgentOS)
#   --skip-desktop              Skip building desktop artifacts (host + CLI + relay only)
#   --jobs <N>                  Cargo build parallelism inside Docker (default: 2 host, 1 desktop)
#   --native-linux              Build Linux target directly on this host instead of Ubuntu 22.04 Docker
#   --docker-cmd <cmd>          Container engine: docker or podman (default: auto-detect)
#   --sign-identity <id>        macOS Developer ID Application identity (default: ad-hoc "-")
#   --notarize-profile <name>   macOS `xcrun notarytool` keychain profile for DMG notarization
#   --release-key <path>        Ed25519 key for signing SHA256SUMS.txt (default: ~/.config/agenthost/release-signing.key)
#   --no-sign                   Skip signing SHA256SUMS.txt on --publish (not recommended)
#   --dry-run                   Build artifacts in dist/<version> without uploading to GitHub
#   --publish                   Sign SHA256SUMS.txt and mark the GitHub release as published
#   -h, --help                  Show this help
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

version=""
targets=""
repo="${AGENTHOST_REPO:-Ngineer101/AgentOS}"
skip_desktop=0
jobs=""
native_linux=0
docker_cmd=""
sign_identity="-"
notarize_profile=""
release_key="${AGENTHOST_RELEASE_SIGNING_KEY:-$HOME/.config/agenthost/release-signing.key}"
no_sign=0
dry_run=0
publish=0

while (( $# )); do
  a="$1"; shift
  case "$a" in
    --version) version="${1:?--version needs a tag like v0.2.0}"; shift ;;
    --version=*) version="${a#--version=}" ;;
    --targets) targets="${1:?--targets needs a comma-separated list}"; shift ;;
    --targets=*) targets="${a#--targets=}" ;;
    --repo) repo="${1:?--repo needs owner/name}"; shift ;;
    --repo=*) repo="${a#--repo=}" ;;
    --skip-desktop) skip_desktop=1 ;;
    --jobs) jobs="${1:?--jobs needs a positive integer}"; shift ;;
    --jobs=*) jobs="${a#--jobs=}" ;;
    --native-linux) native_linux=1 ;;
    --docker-cmd) docker_cmd="${1:?--docker-cmd needs docker or podman}"; shift ;;
    --docker-cmd=*) docker_cmd="${a#--docker-cmd=}" ;;
    --sign-identity) sign_identity="${1:?--sign-identity needs a value}"; shift ;;
    --sign-identity=*) sign_identity="${a#--sign-identity=}" ;;
    --notarize-profile) notarize_profile="${1:?--notarize-profile needs a keychain profile}"; shift ;;
    --notarize-profile=*) notarize_profile="${a#--notarize-profile=}" ;;
    --release-key) release_key="${1:?--release-key needs a file path}"; shift ;;
    --release-key=*) release_key="${a#--release-key=}" ;;
    --no-sign) no_sign=1 ;;
    --dry-run) dry_run=1 ;;
    --publish) publish=1 ;;
    -h|--help) sed -n '2,33p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $a (try --help)" >&2; exit 2 ;;
  esac
done

if [[ -z "$version" ]]; then
  echo "error: --version is required (example: --version v0.2.0)" >&2
  exit 2
fi
if [[ ! "$version" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$ ]]; then
  echo "error: version must look like v0.2.0 (got: $version)" >&2
  exit 2
fi

host_os="$(uname -s)"
host_arch="$(uname -m)"
if [[ -z "$targets" ]]; then
  case "$host_os:$host_arch" in
    Darwin:arm64) targets="darwin-arm64,relay" ;;
    Linux:x86_64) targets="linux-x86_64,relay" ;;
    Linux:aarch64|Linux:arm64) targets="linux-aarch64,relay" ;;
    *) echo "error: unsupported host $host_os/$host_arch; pass --targets explicitly" >&2; exit 1 ;;
  esac
fi

if [[ -z "$docker_cmd" ]]; then
  if command -v docker >/dev/null 2>&1; then docker_cmd=docker
  elif command -v podman >/dev/null 2>&1; then docker_cmd=podman
  fi
fi

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

dist="$root/dist/$version"
mkdir -p "$dist"
uploaded=()

build_linux_target() {
  local target="$1" # linux-x86_64 or linux-aarch64
  local docker_platform=""
  case "$target" in
    linux-x86_64) docker_platform="linux/amd64" ;;
    linux-aarch64) docker_platform="linux/arm64" ;;
    *) echo "error: unknown Linux target $target" >&2; exit 1 ;;
  esac

  local out_dir="$dist/staging-$target"
  rm -rf "$out_dir"
  mkdir -p "$out_dir"

  if (( native_linux )); then
    if [[ "$host_os" != "Linux" ]]; then
      echo "error: --native-linux requires a Linux host" >&2; exit 1
    fi
    echo "==> building $target natively (warning: linked against this machine's glibc)"
    AGENTHOST_RELEASE_VERSION="$version" cargo build --release --manifest-path "$root/Cargo.toml" -p agenthost-host -p agenthost-cli
    cp "$root/target/release/agenthostd" "$root/target/release/agenthost" "$out_dir/"
    if (( ! skip_desktop )); then
      AGENTHOST_RELEASE_VERSION="$version" cargo build --release --manifest-path "$root/desktop/Cargo.toml"
      cp "$root/desktop/target/release/agenthost-desktop" "$out_dir/"
    fi
  else
    if [[ -z "$docker_cmd" ]]; then
      echo "error: docker or podman is required to build portable Ubuntu 22.04 Linux binaries (or pass --native-linux)" >&2
      exit 1
    fi
    local image="agentos-linux-release:${target}"
    echo "==> building Ubuntu 22.04 container image ($docker_platform)"
    "$docker_cmd" build --platform "$docker_platform" \
      -f "$root/packaging/Dockerfile.linux-release" \
      -t "$image" \
      "$root/packaging"

    local host_jobs="${jobs:-2}"
    local desktop_jobs="${jobs:-1}"
    local cache_vol="agentos-cargo-cache-${target}"
    local target_vol="agentos-target-cache-${target}"
    local desktop_cmd=""
    if (( ! skip_desktop )); then
      desktop_cmd="cargo build --release -j ${desktop_jobs} --manifest-path /src/desktop/Cargo.toml --bin agenthost-desktop --target-dir /cache/desktop-target && cp /cache/desktop-target/release/agenthost-desktop /out/"
    fi

    echo "==> compiling $target inside Ubuntu 22.04 container (host -j${host_jobs}, desktop -j${desktop_jobs})"
    "$docker_cmd" run --rm --platform "$docker_platform" \
      -e CARGO_INCREMENTAL=0 \
      -e AGENTHOST_RELEASE_VERSION="$version" \
      -v "$root:/src:ro" \
      -v "$out_dir:/out" \
      -v "$cache_vol:/usr/local/cargo/registry" \
      -v "$target_vol:/cache" \
      "$image" \
      bash -euo pipefail -c "
        cargo build --release -j ${host_jobs} --manifest-path /src/Cargo.toml --target-dir /cache/host-target -p agenthost-host -p agenthost-cli
        cp /cache/host-target/release/agenthostd /cache/host-target/release/agenthost /out/
        ${desktop_cmd}
      "
  fi

  local host_tar="$dist/agentos-host-${version}-${target}.tar.gz"
  tar -czf "$host_tar" -C "$out_dir" agenthostd agenthost
  uploaded+=("$host_tar")
  echo "==> built $host_tar"

  if (( ! skip_desktop )) && [[ -f "$out_dir/agenthost-desktop" ]]; then
    cp "$root/desktop/assets/app-icon.png" "$out_dir/app-icon.png"
    local desk_tar="$dist/agentos-desktop-${version}-${target}.tar.gz"
    tar -czf "$desk_tar" -C "$out_dir" agenthost-desktop app-icon.png
    uploaded+=("$desk_tar")
    echo "==> built $desk_tar"
  fi

  rm -rf "$out_dir"
}

build_darwin_arm64() {
  if [[ "$host_os" != "Darwin" ]]; then
    echo "error: darwin-arm64 must be built natively on macOS" >&2
    exit 1
  fi
  echo "==> building host and CLI for darwin-arm64"
  AGENTHOST_RELEASE_VERSION="$version" cargo build --release --manifest-path "$root/Cargo.toml" -p agenthost-host -p agenthost-cli

  local stage="$dist/staging-darwin-arm64"
  rm -rf "$stage"
  mkdir -p "$stage"
  cp "$root/target/release/agenthostd" "$root/target/release/agenthost" "$stage/"
  if [[ "$sign_identity" != "-" ]]; then
    codesign --force --options runtime --timestamp --sign "$sign_identity" "$stage/agenthostd" "$stage/agenthost"
  fi

  local host_tar="$dist/agentos-host-${version}-darwin-arm64.tar.gz"
  tar -czf "$host_tar" -C "$stage" agenthostd agenthost
  uploaded+=("$host_tar")
  echo "==> built $host_tar"

  if (( ! skip_desktop )); then
    echo "==> building desktop app for darwin-arm64"
    AGENTHOST_RELEASE_VERSION="$version" cargo build --release --manifest-path "$root/desktop/Cargo.toml"

    local short_ver="${version#v}"
    local app="$stage/AgentOS.app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    cp "$root/desktop/assets/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
    cp "$root/desktop/target/release/agenthost-desktop" "$app/Contents/MacOS/agenthost-desktop"
    chmod 755 "$app/Contents/MacOS/agenthost-desktop"
    cat >"$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>AgentOS</string>
  <key>CFBundleDisplayName</key><string>AgentOS</string>
  <key>CFBundleIdentifier</key><string>dev.agenthost.desktop</string>
  <key>CFBundleExecutable</key><string>agenthost-desktop</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${short_ver}</string>
  <key>CFBundleVersion</key><string>${short_ver}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>AgentOS records your voice to turn it into text.</string>
</dict>
</plist>
EOF
    if [[ "$sign_identity" == "-" ]]; then
      codesign --force --sign - --identifier dev.agenthost.desktop "$app"
    else
      codesign --force --deep --options runtime --timestamp --sign "$sign_identity" --identifier dev.agenthost.desktop "$app"
    fi

    local dmg_src="$stage/dmg"
    mkdir -p "$dmg_src"
    cp -R "$app" "$dmg_src/AgentOS.app"
    ln -s /Applications "$dmg_src/Applications"

    local dmg="$dist/AgentOS-${version}-darwin-arm64.dmg"
    rm -f "$dmg"
    hdiutil create -volname "AgentOS" -srcfolder "$dmg_src" -ov -format UDZO "$dmg" >/dev/null
    if [[ "$sign_identity" != "-" ]]; then
      codesign --force --timestamp --sign "$sign_identity" "$dmg"
    fi
    if [[ -n "$notarize_profile" ]]; then
      echo "==> notarizing $dmg"
      xcrun notarytool submit "$dmg" --keychain-profile "$notarize_profile" --wait
      xcrun stapler staple "$dmg"
    fi
    uploaded+=("$dmg")
    echo "==> built $dmg"

    # Also archive AgentOS.app as a tar.gz for fast in-app self-updates without mounting a DMG.
    local app_tar="$dist/AgentOS-${version}-darwin-arm64.tar.gz"
    tar -czf "$app_tar" -C "$stage" AgentOS.app
    uploaded+=("$app_tar")
    echo "==> built $app_tar"

    # Generate a matching Homebrew Cask stanza for convenience.
    local dmg_sha
    dmg_sha="$(sha256_file "$dmg")"
    cat >"$dist/agentos.rb" <<EOF
cask "agentos" do
  version "${short_ver}"
  sha256 "${dmg_sha}"

  url "https://github.com/${repo}/releases/download/v#{version}/AgentOS-v#{version}-darwin-arm64.dmg"
  name "AgentOS"
  desc "Self-hosted coding agent host and desktop app"
  homepage "https://github.com/${repo}"

  depends_on arch: :arm64
  depends_on macos: ">= :ventura"

  app "AgentOS.app"
end
EOF
    echo "==> wrote Homebrew Cask formula to $dist/agentos.rb"
  fi

  rm -rf "$stage"
}

build_relay_bundle() {
  echo "==> bundling Cloudflare Worker relay"
  local stage="$dist/staging-relay"
  rm -rf "$stage"
  mkdir -p "$stage"
  (
    cd "$root/relay"
    if [[ ! -d node_modules ]]; then
      npm ci
    fi
    npx wrangler deploy --dry-run --outdir "$stage" >/dev/null
  )
  # Rewrite `main = "src/index.ts"` -> `main = "index.js"` so `agenthost relay setup`
  # can deploy the pre-bundled Worker directly with `wrangler deploy --no-bundle`.
  sed 's|^main = "src/index\.ts"|main = "index.js"|' "$root/relay/wrangler.toml" >"$stage/wrangler.toml"
  cp "$root/relay/README.md" "$stage/README.md"

  local relay_tar="$dist/agentos-relay-${version}.tar.gz"
  local relay_alias="$dist/agentos-relay.tar.gz"
  tar -czf "$relay_tar" -C "$stage" .
  cp "$relay_tar" "$relay_alias"
  uploaded+=("$relay_tar" "$relay_alias")
  echo "==> built $relay_tar (and latest alias $relay_alias)"
  rm -rf "$stage"
}

if grep -q 'pub const TOOLS_MANIFEST_PUBLIC_KEY: Option<&str> = None;' "$root/crates/host/src/tools_manifest.rs"; then
  echo "warning: TOOLS_MANIFEST_PUBLIC_KEY is not configured in crates/host/src/tools_manifest.rs." >&2
  echo "         Run \`scripts/update-tools-manifest.sh --sign-only\` once so released binaries can run \`agenthostd update-tools\`." >&2
fi
if grep -q 'pub const RELEASE_SIGNING_PUBLIC_KEY: Option<&str> = None;' "$root/crates/updater/src/lib.rs"; then
  echo "warning: RELEASE_SIGNING_PUBLIC_KEY is not configured in crates/updater/src/lib.rs." >&2
  echo "         Run \`agenthostd release-keygen\` and commit the public key so clients can verify signed releases." >&2
fi

IFS=',' read -r -a target_list <<<"$targets"
for t in "${target_list[@]}"; do
  t="${t// /}"
  case "$t" in
    linux-x86_64|linux-aarch64) build_linux_target "$t" ;;
    darwin-arm64) build_darwin_arm64 ;;
    relay) build_relay_bundle ;;
    "") ;;
    *) echo "error: unknown target '$t' (expected linux-x86_64, linux-aarch64, darwin-arm64, relay)" >&2; exit 2 ;;
  esac
done

# Write local SHA256SUMS.txt for everything built in this run.
sums="$dist/SHA256SUMS.txt"
: >"$sums"
for f in "${uploaded[@]}"; do
  printf '%s  %s\n' "$(sha256_file "$f")" "$(basename "$f")" >>"$sums"
done
echo "==> local checksums:"
cat "$sums"

if (( dry_run )); then
  echo "==> dry run complete; artifacts are in $dist"
  exit 0
fi

if ! command -v gh >/dev/null 2>&1; then
  echo "error: GitHub CLI (gh) is required to upload releases (install gh, or pass --dry-run)" >&2
  exit 1
fi
gh auth status >/dev/null

# Ensure the draft release exists.
if ! gh release view "$version" --repo "$repo" >/dev/null 2>&1; then
  echo "==> creating draft GitHub release $version on $repo"
  gh release create "$version" --repo "$repo" --draft --title "AgentOS $version" --generate-notes
else
  echo "==> updating existing GitHub release $version on $repo"
fi

# Merge SHA256SUMS.txt with any checksums already uploaded by another build machine.
merged_sums="$dist/SHA256SUMS.merged.txt"
existing_sums="$dist/SHA256SUMS.existing.txt"
rm -f "$existing_sums" "$merged_sums"
if gh release download "$version" --repo "$repo" -p "SHA256SUMS.txt" -O "$existing_sums" >/dev/null 2>&1; then
  cp "$existing_sums" "$merged_sums"
else
  : >"$merged_sums"
fi
for f in "${uploaded[@]}"; do
  name="$(basename "$f")"
  # Remove any previous line for this filename, then append the fresh hash.
  grep -vE "  ${name}\$" "$merged_sums" >"$merged_sums.tmp" || true
  mv "$merged_sums.tmp" "$merged_sums"
  printf '%s  %s\n' "$(sha256_file "$f")" "$name" >>"$merged_sums"
done
LC_ALL=C sort -k2 "$merged_sums" >"$sums"
rm -f "$existing_sums" "$merged_sums"

run_hostd_for_sign() {
  if [[ -x "$root/target/release/agenthostd" ]]; then
    "$root/target/release/agenthostd" "$@"
  elif [[ -x "$root/target/debug/agenthostd" ]]; then
    "$root/target/debug/agenthostd" "$@"
  else
    cargo run --quiet --manifest-path "$root/Cargo.toml" -p agenthost-host --bin agenthostd -- "$@"
  fi
}

sig_upload=()
if (( publish && ! no_sign )); then
  configured_pk="$(sed -nE 's/^pub const RELEASE_SIGNING_PUBLIC_KEY: Option<&str> = Some\("([^"]+)"\);/\1/p' "$root/crates/updater/src/lib.rs")"
  if [[ -z "$configured_pk" ]]; then
    echo "error: RELEASE_SIGNING_PUBLIC_KEY is not configured in crates/updater/src/lib.rs." >&2
    echo "       Run \`agenthostd release-keygen\`, paste the public key into crates/updater/src/lib.rs, commit, and rebuild before --publish (or pass --no-sign)." >&2
    exit 1
  fi
  if [[ ! -f "$release_key" ]]; then
    echo "error: release signing key not found at $release_key (pass --release-key <path> or set AGENTHOST_RELEASE_SIGNING_KEY)" >&2
    exit 1
  fi
  actual_pk="$(run_hostd_for_sign release-pubkey --key "$release_key")"
  if [[ "$actual_pk" != "$configured_pk" ]]; then
    echo "error: release signing key $release_key does not match RELEASE_SIGNING_PUBLIC_KEY in crates/updater/src/lib.rs" >&2
    echo "  key pubkey:  $actual_pk" >&2
    echo "  configured:  $configured_pk" >&2
    exit 1
  fi
  echo "==> signing SHA256SUMS.txt for $version"
  run_hostd_for_sign release-sign "$sums" --tag "$version" --key "$release_key"
  sig_upload+=("${sums}.sig")
fi

echo "==> uploading artifacts to $repo release $version"
gh release upload "$version" --repo "$repo" --clobber "${uploaded[@]}" "$sums" "${sig_upload[@]}"

if (( publish )); then
  echo "==> publishing GitHub release $version"
  gh release edit "$version" --repo "$repo" --draft=false
  echo "==> published: https://github.com/$repo/releases/tag/$version"
else
  echo "==> uploaded to DRAFT release $version."
  echo "    Upload remaining platforms from other machines, or publish now with:"
  echo "    gh release edit $version --repo $repo --draft=false"
fi
