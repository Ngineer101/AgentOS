#!/usr/bin/env bash
# Refresh and sign website/public/tools.json with the latest npm releases of
# @agentclientprotocol/claude-agent-acp and @agentclientprotocol/codex-acp.
#
# First-time setup (once per maintainer):
#   cargo run -p agenthost-host --bin agenthostd -- tools-keygen
#   # Paste the printed public key into TOOLS_MANIFEST_PUBLIC_KEY in
#   # crates/host/src/tools_manifest.rs, commit, and release.
#
# Routine adapter / model update (no Rust release needed):
#   scripts/update-tools-manifest.sh
#   git add website/public/tools.json website/public/tools.json.sig
#   git commit -m "Update tools.json adapters" && git push
#
# Options:
#   --key <path>       Ed25519 private key file (default: ~/.config/agenthost/tools-signing.key)
#   --sign-only        Sign the existing website/public/tools.json without querying npm
#   --no-sign          Refresh website/public/tools.json without signing
#   --claude <ver>     Pin a specific @agentclientprotocol/claude-agent-acp version
#   --codex <ver>      Pin a specific @agentclientprotocol/codex-acp version
#   -h, --help         Show this help
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
manifest="$root/website/public/tools.json"
key="${AGENTHOST_TOOLS_SIGNING_KEY:-$HOME/.config/agenthost/tools-signing.key}"
sign_only=0
no_sign=0
claude_ver=""
codex_ver=""

while (( $# )); do
  a="$1"; shift
  case "$a" in
    --key) key="${1:?--key needs a file path}"; shift ;;
    --key=*) key="${a#--key=}" ;;
    --sign-only) sign_only=1 ;;
    --no-sign) no_sign=1 ;;
    --claude) claude_ver="${1:?--claude needs a version}"; shift ;;
    --claude=*) claude_ver="${a#--claude=}" ;;
    --codex) codex_ver="${1:?--codex needs a version}"; shift ;;
    --codex=*) codex_ver="${a#--codex=}" ;;
    -h|--help) sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $a (try --help)" >&2; exit 2 ;;
  esac
done

claude_pkg="@agentclientprotocol/claude-agent-acp"
codex_pkg="@agentclientprotocol/codex-acp"

if (( ! sign_only )); then
  [[ -n "$claude_ver" ]] || claude_ver="$(npm view "$claude_pkg" version)"
  [[ -n "$codex_ver" ]] || codex_ver="$(npm view "$codex_pkg" version)"

  claude_sri="$(npm view "${claude_pkg}@${claude_ver}" dist.integrity)"
  codex_sri="$(npm view "${codex_pkg}@${codex_ver}" dist.integrity)"

  prev_rev=0
  min_host="0.1.0"
  extra_overrides="[]"
  if [[ -f "$manifest" ]]; then
    prev_rev="$(node -e 'const m=JSON.parse(require("fs").readFileSync(process.argv[1],"utf8")); console.log(m.revision||0)' "$manifest")"
    min_host="$(node -e 'const m=JSON.parse(require("fs").readFileSync(process.argv[1],"utf8")); console.log(m.min_host_version||"0.1.0")' "$manifest")"
    extra_overrides="$(node -e 'const m=JSON.parse(require("fs").readFileSync(process.argv[1],"utf8")); console.log(JSON.stringify(m.adapters?.codex?.extra_overrides||[]))' "$manifest")"
  fi
  next_rev=$(( prev_rev + 1 ))
  published_at="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

  node -e '
    const fs = require("fs");
    const [out, rev, pub, minHost, cPkg, cVer, cSri, xPkg, xVer, xSri, extra] = process.argv.slice(1);
    const doc = {
      schema_version: 1,
      revision: Number(rev),
      published_at: pub,
      min_host_version: minHost,
      adapters: {
        claude: { package: cPkg, version: cVer, integrity: cSri },
        codex: { package: xPkg, version: xVer, integrity: xSri, extra_overrides: JSON.parse(extra) },
      },
    };
    fs.writeFileSync(out, JSON.stringify(doc, null, 2) + "\n");
  ' "$manifest" "$next_rev" "$published_at" "$min_host" \
    "$claude_pkg" "$claude_ver" "$claude_sri" \
    "$codex_pkg" "$codex_ver" "$codex_sri" "$extra_overrides"

  echo "Updated $manifest (revision $next_rev):"
  echo "  claude: $claude_pkg@$claude_ver"
  echo "  codex:  $codex_pkg@$codex_ver"
  echo "Note: review any newly enabled Codex features before signing (codex features list)."
fi

if (( ! no_sign )); then
  if [[ ! -f "$key" ]]; then
    echo "Signing key not found at $key." >&2
    echo "Generate one with: cargo run -p agenthost-host --bin agenthostd -- tools-keygen" >&2
    exit 1
  fi
  if command -v agenthostd >/dev/null 2>&1; then
    agenthostd tools-sign "$manifest" --key "$key"
  else
    cargo run --manifest-path "$root/Cargo.toml" -p agenthost-host --bin agenthostd -- \
      tools-sign "$manifest" --key "$key"
  fi
fi
