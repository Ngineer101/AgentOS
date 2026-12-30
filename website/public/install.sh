#!/bin/sh
# AgentOS installer (macOS and Linux).
#
# Explicit install modes (no auto-detection guesswork):
#   curl -fsSL https://agentos.minimalizt.dev/install.sh | sh -s -- --full
#   curl -fsSL https://agentos.minimalizt.dev/install.sh | sh -s -- --server
#   curl -fsSL https://agentos.minimalizt.dev/install.sh | sh -s -- --desktop-only
#
# Modes:
#   --full             Install host daemon, CLI, and desktop app (this computer)
#   --server           Install headless host daemon and CLI only (skips desktop & screen-relay, enables systemd linger)
#   --desktop-only     Install desktop app only (to pair with a remote host)
#   --uninstall        Remove service, binaries, and app (keeps your data)
#
# Options:
#   --version <vX.Y.Z> Install a specific release tag (default: latest release)
#   --repo <owner/repo> GitHub repo for release downloads (default: Ngineer101/AgentOS)
#   --relay <url>      Configure this relay URL right after install (no rebuild/restart)
#   --with-relay       Run `agenthost relay setup` (Cloudflare Worker deploy) after install
#   --no-relay         Skip the interactive Cloudflare relay setup prompt
#   --from-source      Clone the repo and build from source instead of downloading release binaries
#   -y, --yes          Auto-confirm OS package and sysctl prompts
#   -h, --help         Show this help
set -eu

REPO="${AGENTHOST_REPO:-Ngineer101/AgentOS}"
MODE=""
VERSION=""
RELAY_URL="${AGENTHOST_RELAY_URL:-}"
WITH_RELAY=0
NO_RELAY=0
FROM_SOURCE=0
AUTO_YES=0

usage() {
  cat <<'EOF'
AgentOS installer

Usage:
  install.sh --full          Host daemon, CLI, and desktop app (this computer)
  install.sh --server        Headless host daemon and CLI only (no desktop app)
  install.sh --desktop-only  Desktop app only (connect to a remote host)
  install.sh --uninstall     Remove service, binaries, and app (keeps your data)

Options:
  --version <vX.Y.Z>   Install a specific release tag (default: latest)
  --repo <owner/repo>  GitHub repo (default: Ngineer101/AgentOS)
  --relay <url>        Point the host at an existing relay URL after install
  --with-relay         Deploy and connect the Cloudflare relay after install
  --no-relay           Skip the interactive Cloudflare relay setup prompt
  --from-source        Clone and build from source via scripts/install.sh
  -y, --yes            Auto-confirm OS prerequisite prompts
  -h, --help           Show this help
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --full) MODE=full ;;
    --server|--host-only) MODE=server ;;
    --desktop-only) MODE=desktop ;;
    --uninstall) MODE=uninstall ;;
    --version)
      [ $# -ge 2 ] || { echo "error: --version needs a value" >&2; exit 2; }
      VERSION="$2"; shift
      ;;
    --version=*) VERSION="${1#--version=}" ;;
    --repo)
      [ $# -ge 2 ] || { echo "error: --repo needs a value" >&2; exit 2; }
      REPO="$2"; shift
      ;;
    --repo=*) REPO="${1#--repo=}" ;;
    --relay)
      [ $# -ge 2 ] || { echo "error: --relay needs a URL" >&2; exit 2; }
      RELAY_URL="$2"; shift
      ;;
    --relay=*) RELAY_URL="${1#--relay=}" ;;
    --with-relay) WITH_RELAY=1 ;;
    --no-relay) NO_RELAY=1 ;;
    --from-source) FROM_SOURCE=1 ;;
    -y|--yes) AUTO_YES=1 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "error: unknown option: $1 (try --help)" >&2; exit 2 ;;
  esac
  shift
done

have_tty() {
  ( : </dev/tty >/dev/tty ) 2>/dev/null
}

prompt_line() {
  # $1 = prompt text, prints answer to stdout.
  if have_tty; then
    printf '%s' "$1" >/dev/tty
    IFS= read -r ans </dev/tty || ans=""
    printf '%s' "$ans"
  else
    printf ''
  fi
}

confirm() {
  # $1 = question, $2 = default ("y" or "n")
  if [ "$AUTO_YES" -eq 1 ]; then
    return 0
  fi
  if ! have_tty; then
    [ "$2" = "y" ]
    return
  fi
  if [ "$2" = "y" ]; then
    ans="$(prompt_line "$1 [Y/n] ")"
    case "$ans" in
      n|N|no|NO|No) return 1 ;;
      *) return 0 ;;
    esac
  else
    ans="$(prompt_line "$1 [y/N] ")"
    case "$ans" in
      y|Y|yes|YES|Yes) return 0 ;;
      *) return 1 ;;
    esac
  fi
}

# Explicit mode selection: never auto-detect server vs desktop silently.
if [ -z "$MODE" ]; then
  if have_tty; then
    cat >/dev/tty <<'EOF'
What do you want to install?
  1) Full         — host daemon, CLI, and desktop app (this computer)
  2) Server       — headless host daemon and CLI only (no desktop app)
  3) Desktop only — app to connect to a remote host
EOF
    choice="$(prompt_line "Choose [1-3]: ")"
    case "$choice" in
      1) MODE=full ;;
      2) MODE=server ;;
      3) MODE=desktop ;;
      *) echo "error: invalid choice (pass --full, --server, or --desktop-only)" >&2; exit 2 ;;
    esac
  else
    echo "error: specify an install mode: --full, --server, or --desktop-only" >&2
    exit 2
  fi
fi

OS="$(uname -s)"
ARCH_RAW="$(uname -m)"
case "$OS" in
  Darwin) OS_KEY=darwin ;;
  Linux) OS_KEY=linux ;;
  *) echo "error: unsupported OS: $OS (macOS and Linux only)" >&2; exit 1 ;;
esac
case "$ARCH_RAW" in
  x86_64|amd64) ARCH_KEY=x86_64 ;;
  arm64|aarch64) ARCH_KEY=aarch64 ;;
  *) echo "error: unsupported architecture: $ARCH_RAW" >&2; exit 1 ;;
esac
if [ "$OS_KEY" = "darwin" ]; then
  if [ "$ARCH_KEY" != "aarch64" ]; then
    echo "error: prebuilt macOS releases are Apple Silicon (arm64) only; use --from-source on Intel Macs" >&2
    exit 1
  fi
  TARGET="darwin-arm64"
else
  TARGET="linux-${ARCH_KEY}"
fi

BIN_DIR="$HOME/.local/bin"
CONF_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/agenthost"
if [ "$OS_KEY" = "darwin" ]; then
  DATA_DIR="$HOME/Library/Application Support/agenthost"
  LABEL="dev.agenthost.host"
  PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
  DOMAIN="gui/$(id -u)"
  APP="$HOME/Applications/AgentOS.app"
  OLD_APP="$HOME/Applications/AgentHost.app"
else
  DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/agenthost"
  UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
  UNIT="$UNIT_DIR/agenthost.service"
  DESKTOP_FILE="${XDG_DATA_HOME:-$HOME/.local/share}/applications/agenthost.desktop"
  ICON_FILE="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/512x512/apps/agenthost.png"
fi

xml_escape() {
  printf '%s' "$1" | sed 's/&/\&amp;/g; s/</\&lt;/g; s/>/\&gt;/g'
}

put_bin() {
  src="$1"
  dst="$2"
  mkdir -p "$(dirname "$dst")"
  tmp="${dst}.new.$$"
  cp "$src" "$tmp"
  chmod 755 "$tmp"
  mv -f "$tmp" "$dst"
}

desktop_running() {
  pgrep -f '(^|/)agenthost-desktop( |$)' >/dev/null 2>&1
}

stop_desktop() {
  desktop_running || return 0
  echo "==> quitting the desktop app"
  pkill -TERM -f '(^|/)agenthost-desktop( |$)' >/dev/null 2>&1 || true
  i=0
  while [ "$i" -lt 50 ]; do
    desktop_running || return 0
    sleep 0.1
    i=$((i + 1))
  done
  pkill -KILL -f '(^|/)agenthost-desktop( |$)' >/dev/null 2>&1 || true
}

stop_service() {
  if [ "$OS_KEY" = "darwin" ]; then
    launchctl bootout "$DOMAIN/$LABEL" >/dev/null 2>&1 || true
  else
    if command -v systemctl >/dev/null 2>&1 && systemctl --user is-active --quiet agenthost.service 2>/dev/null; then
      systemctl --user kill --kill-whom=main --signal=TERM agenthost.service >/dev/null 2>&1 || true
      i=0
      while [ "$i" -lt 300 ]; do
        systemctl --user is-active --quiet agenthost.service 2>/dev/null || break
        sleep 0.1
        i=$((i + 1))
      done
    fi
    if command -v systemctl >/dev/null 2>&1; then
      systemctl --user stop agenthost.service >/dev/null 2>&1 || true
    fi
  fi
  if pgrep -x agenthostd >/dev/null 2>&1; then
    pkill -TERM -x agenthostd >/dev/null 2>&1 || true
    i=0
    while [ "$i" -lt 150 ]; do
      pgrep -x agenthostd >/dev/null 2>&1 || break
      sleep 0.1
      i=$((i + 1))
    done
    pkill -KILL -x agenthostd >/dev/null 2>&1 || true
  fi
}

if [ "$MODE" = "uninstall" ]; then
  stop_desktop
  stop_service
  if [ "$OS_KEY" = "darwin" ]; then
    rm -f "$PLIST"
    rm -rf "$APP" "$OLD_APP"
  else
    if command -v systemctl >/dev/null 2>&1; then
      systemctl --user disable agenthost.service >/dev/null 2>&1 || true
    fi
    rm -f "$UNIT" "$DESKTOP_FILE" "$ICON_FILE" "$BIN_DIR/agenthost-desktop"
    if command -v systemctl >/dev/null 2>&1; then
      systemctl --user daemon-reload >/dev/null 2>&1 || true
    fi
  fi
  rm -f "$BIN_DIR/agenthostd" "$BIN_DIR/agenthost" "$CONF_DIR/relay-url"
  echo "==> uninstalled. Your data is still in: $DATA_DIR"
  echo "    (delete it to remove sessions, workspaces, pairings, and installed tools)"
  exit 0
fi

if [ "$FROM_SOURCE" -eq 1 ]; then
  command -v git >/dev/null 2>&1 || { echo "error: git is required for --from-source" >&2; exit 1; }
  src_dir="${AGENTHOST_SRC_DIR:-$HOME/.local/src/AgentOS}"
  if [ -d "$src_dir/.git" ]; then
    echo "==> updating $src_dir"
    git -C "$src_dir" pull --ff-only
  else
    echo "==> cloning https://github.com/${REPO}.git into $src_dir"
    mkdir -p "$(dirname "$src_dir")"
    git clone "https://github.com/${REPO}.git" "$src_dir"
  fi
  set --
  case "$MODE" in
    server) set -- --server ;;
    desktop) set -- --desktop-only ;;
    full) ;;
  esac
  if [ -n "$RELAY_URL" ]; then
    set -- "$@" --relay "$RELAY_URL"
  fi
  exec "$src_dir/scripts/install.sh" "$@"
fi

command -v curl >/dev/null 2>&1 || { echo "error: curl is required" >&2; exit 1; }
command -v tar >/dev/null 2>&1 || { echo "error: tar is required" >&2; exit 1; }

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    echo "error: sha256sum or shasum is required to verify downloads" >&2
    exit 1
  fi
}

resolve_version() {
  if [ -n "$VERSION" ]; then
    case "$VERSION" in
      v*) printf '%s' "$VERSION" ;;
      *) printf 'v%s' "$VERSION" ;;
    esac
    return 0
  fi
  effective="$(curl -fsSL -o /dev/null -w '%{url_effective}' "https://github.com/${REPO}/releases/latest" 2>/dev/null || true)"
  tag="${effective##*/}"
  if [ -z "$tag" ] || [ "$tag" = "latest" ] || [ "$tag" = "releases" ]; then
    echo "error: could not find a published GitHub release for ${REPO}." >&2
    echo "       To build from source instead, re-run with --from-source." >&2
    exit 1
  fi
  printf '%s' "$tag"
}

check_linux_prereqs() {
  missing=""
  command -v bwrap >/dev/null 2>&1 || missing="$missing bubblewrap"
  command -v socat >/dev/null 2>&1 || missing="$missing socat"
  command -v rg >/dev/null 2>&1 || missing="$missing ripgrep"

  if [ -n "$missing" ]; then
    echo "==> missing Linux sandbox prerequisites:$missing"
    pkg_cmd=""
    if command -v apt-get >/dev/null 2>&1; then
      pkg_cmd="sudo apt-get update && sudo apt-get install -y$missing"
    elif command -v dnf >/dev/null 2>&1; then
      pkg_cmd="sudo dnf install -y$missing"
    elif command -v pacman >/dev/null 2>&1; then
      pkg_cmd="sudo pacman -S --needed$missing"
    elif command -v apk >/dev/null 2>&1; then
      pkg_cmd="sudo apk add$missing"
    fi
    if [ -n "$pkg_cmd" ] && confirm "Install them now ($pkg_cmd)?" "y"; then
      sh -c "$pkg_cmd"
    else
      echo "note: install$missing before starting agent sessions" >&2
    fi
  fi

  # Ubuntu 24.04+ restricts unprivileged user namespaces needed by bubblewrap.
  if [ -r /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]; then
    val="$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns 2>/dev/null || echo 0)"
    if [ "$val" = "1" ]; then
      echo "==> Ubuntu AppArmor restricts unprivileged user namespaces (required for bubblewrap sandboxes)"
      if confirm "Allow unprivileged user namespaces persistently (/etc/sysctl.d/99-agenthost.conf)?" "y"; then
        printf 'kernel.apparmor_restrict_unprivileged_userns=0\n' | sudo tee /etc/sysctl.d/99-agenthost.conf >/dev/null
        sudo sysctl -p /etc/sysctl.d/99-agenthost.conf >/dev/null
      else
        echo "note: run 'sudo sysctl kernel.apparmor_restrict_unprivileged_userns=0' or sandboxes will fail" >&2
      fi
    fi
  fi
}

check_node() {
  if ! command -v node >/dev/null 2>&1 || ! command -v npm >/dev/null 2>&1; then
    echo "error: Node.js 22+ and npm are required for AgentOS adapters and sandbox-runtime." >&2
    echo "       Install Node.js (https://nodejs.org) and re-run this installer." >&2
    exit 1
  fi
  node_major="$(node -p 'process.versions.node.split(".")[0]' 2>/dev/null || echo 0)"
  if [ "$node_major" -lt 22 ] 2>/dev/null; then
    echo "warning: Node.js v22+ is recommended (found v$(node -v 2>/dev/null || echo unknown))" >&2
  fi
}

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/agentos-install.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

TAG="$(resolve_version)"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
echo "==> installing AgentOS ${TAG} (mode: ${MODE}, target: ${TARGET})"

SUMS_FILE="$TMP_DIR/SHA256SUMS.txt"
echo "==> fetching checksums"
if ! curl -fsSL -o "$SUMS_FILE" "${BASE_URL}/SHA256SUMS.txt"; then
  echo "error: failed to download ${BASE_URL}/SHA256SUMS.txt" >&2
  echo "       Re-run with --from-source if this release has not been published yet." >&2
  exit 1
fi

download_verified() {
  asset="$1"
  out="$TMP_DIR/$asset"
  expected="$(awk -v name="$asset" '$2 == name { print $1; exit }' "$SUMS_FILE")"
  if [ -z "$expected" ]; then
    echo "error: asset $asset not found in SHA256SUMS.txt for ${TAG}" >&2
    echo "       Re-run with --from-source to build for ${TARGET}." >&2
    exit 1
  fi
  echo "==> downloading $asset" >&2
  curl -fsSL -o "$out" "${BASE_URL}/${asset}"
  actual="$(sha256_file "$out")"
  if [ "$actual" != "$expected" ]; then
    echo "error: checksum mismatch for $asset (expected $expected, got $actual)" >&2
    exit 1
  fi
  printf '%s' "$out"
}

install_macos_app_from_dmg() {
  dmg="$1"
  mount_dir="$TMP_DIR/dmg-mount"
  mkdir -p "$mount_dir"
  echo "==> installing $APP"
  hdiutil attach -nobrowse -readonly -quiet -mountpoint "$mount_dir" "$dmg"
  rm -rf "$OLD_APP" "$APP"
  mkdir -p "$(dirname "$APP")"
  cp -R "$mount_dir/AgentOS.app" "$APP"
  hdiutil detach -quiet "$mount_dir" || true
  if [ -x "$BIN_DIR/agenthostd" ] && [ "$MODE" != "desktop" ]; then
    ln -sfn "$BIN_DIR/agenthostd" "$APP/Contents/MacOS/agenthostd"
  else
    rm -f "$APP/Contents/MacOS/agenthostd"
  fi
  touch "$APP"
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP" >/dev/null 2>&1 || true
}

install_linux_desktop_from_tar() {
  tarball="$1"
  ext="$TMP_DIR/desktop"
  mkdir -p "$ext"
  tar -xzf "$tarball" -C "$ext"
  echo "==> installing desktop app"
  put_bin "$ext/agenthost-desktop" "$BIN_DIR/agenthost-desktop"
  mkdir -p "$(dirname "$DESKTOP_FILE")" "$(dirname "$ICON_FILE")"
  if [ -f "$ext/app-icon.png" ]; then
    cp "$ext/app-icon.png" "$ICON_FILE"
  fi
  cat >"$DESKTOP_FILE" <<EOF
[Desktop Entry]
Type=Application
Name=AgentOS
Comment=Run coding agents on this computer
Exec=$BIN_DIR/agenthost-desktop
Icon=agenthost
Terminal=false
Categories=Development;
EOF
}

if [ "$MODE" != "desktop" ]; then
  if [ "$OS_KEY" = "linux" ]; then
    check_linux_prereqs
  fi
  check_node
fi

HOST_ASSET=""
DESKTOP_ASSET=""
if [ "$MODE" != "desktop" ]; then
  HOST_ASSET="$(download_verified "agentos-host-${TAG}-${TARGET}.tar.gz")"
fi
if [ "$MODE" = "full" ] || [ "$MODE" = "desktop" ]; then
  if [ "$OS_KEY" = "darwin" ]; then
    DESKTOP_ASSET="$(download_verified "AgentOS-${TAG}-darwin-arm64.dmg")"
  else
    DESKTOP_ASSET="$(download_verified "agentos-desktop-${TAG}-${TARGET}.tar.gz")"
  fi
fi

WAS_RUNNING=0
if desktop_running; then
  WAS_RUNNING=1
fi
stop_desktop

if [ "$MODE" = "desktop" ]; then
  if [ "$OS_KEY" = "darwin" ]; then
    install_macos_app_from_dmg "$DESKTOP_ASSET"
  else
    install_linux_desktop_from_tar "$DESKTOP_ASSET"
  fi
  echo "==> to connect: on your host run 'agenthost device pair' (or Settings -> Devices there),"
  echo "    then open AgentOS here, choose \"Pair with a Remote Host...\" and paste the link."
  if [ "$WAS_RUNNING" -eq 1 ]; then
    echo "==> reopening the desktop app"
    if [ "$OS_KEY" = "darwin" ]; then open "$APP"; else nohup "$BIN_DIR/agenthost-desktop" >/dev/null 2>&1 & fi
  elif [ "$OS_KEY" = "darwin" ]; then
    echo "==> done. Open AgentOS from ~/Applications (or: open \"$APP\")"
  else
    echo "==> done. Open AgentOS from your app launcher (or run agenthost-desktop)"
  fi
  exit 0
fi

# Host + CLI install (--full or --server).
stop_service

HOST_EXT="$TMP_DIR/host"
mkdir -p "$HOST_EXT"
tar -xzf "$HOST_ASSET" -C "$HOST_EXT"
echo "==> installing binaries into $BIN_DIR"
put_bin "$HOST_EXT/agenthostd" "$BIN_DIR/agenthostd"
put_bin "$HOST_EXT/agenthost" "$BIN_DIR/agenthost"

echo "==> installing agent adapters and sandbox runtime"
if [ "$MODE" = "server" ]; then
  "$BIN_DIR/agenthostd" install-tools --no-screen
else
  "$BIN_DIR/agenthostd" install-tools
fi
# Apply any newer signed adapter manifest if online and configured (best-effort).
"$BIN_DIR/agenthostd" update-tools 2>/dev/null || true

if [ "$MODE" = "full" ]; then
  if [ "$OS_KEY" = "darwin" ]; then
    install_macos_app_from_dmg "$DESKTOP_ASSET"
  else
    install_linux_desktop_from_tar "$DESKTOP_ASSET"
  fi
fi

mkdir -p "$DATA_DIR/logs"
HOST_PATH="$BIN_DIR:$PATH"

start_service() {
  echo "==> starting the host service"
  if [ "$OS_KEY" = "darwin" ]; then
    mkdir -p "$(dirname "$PLIST")"
    cat >"$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key>
  <array>
    <string>$(xml_escape "$BIN_DIR/agenthostd")</string>
    <string>run</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>$(xml_escape "$HOST_PATH")</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>ExitTimeOut</key><integer>30</integer>
  <key>StandardOutPath</key><string>$(xml_escape "$DATA_DIR/logs/host.log")</string>
  <key>StandardErrorPath</key><string>$(xml_escape "$DATA_DIR/logs/host.log")</string>
</dict>
</plist>
EOF
    ok=0
    for _ in 1 2 3 4 5; do
      if launchctl bootstrap "$DOMAIN" "$PLIST" 2>/dev/null; then ok=1; break; fi
      sleep 1
    done
    [ "$ok" -eq 1 ] || launchctl bootstrap "$DOMAIN" "$PLIST"
  else
    mkdir -p "$UNIT_DIR"
    if [ -z "${XDG_RUNTIME_DIR:-}" ] && [ -d "/run/user/$(id -u)" ]; then
      export XDG_RUNTIME_DIR="/run/user/$(id -u)"
    fi
    cat >"$UNIT" <<EOF
[Unit]
Description=AgentOS host daemon

[Service]
ExecStart="$BIN_DIR/agenthostd" run
Environment="PATH=$HOST_PATH"
Environment="AGENTHOST_CGROUPS=1"
Delegate=yes
OOMPolicy=continue
Restart=on-failure
RestartSec=2
KillMode=mixed
TimeoutStopSec=30
StandardOutput=append:$DATA_DIR/logs/host.log
StandardError=append:$DATA_DIR/logs/host.log

[Install]
WantedBy=default.target
EOF
    systemctl --user daemon-reload
    systemctl --user enable --now agenthost.service >/dev/null
    if [ "$MODE" = "server" ] && command -v loginctl >/dev/null 2>&1; then
      if loginctl enable-linger "$USER" 2>/dev/null || sudo loginctl enable-linger "$USER" 2>/dev/null; then
        echo "==> enabled systemd linger for $USER (host stays running after SSH logout)"
      else
        echo "note: could not enable systemd linger automatically; run 'sudo loginctl enable-linger $USER'" >&2
      fi
    fi
  fi

  log="$DATA_DIR/logs/host.log"
  i=0
  while [ "$i" -lt 100 ]; do
    if "$BIN_DIR/agenthost" --json status >/dev/null 2>&1; then
      echo "==> host is running (log: $log)"
      return 0
    fi
    sleep 0.1
    i=$((i + 1))
  done
  echo "the host is not accepting connections yet; last log lines:" >&2
  tail -n 20 "$log" >&2 2>/dev/null || true
}

start_service

# Relay setup (live via RPC, no rebuild or restart needed).
# Migrate legacy ~/.config/agenthost/relay-url from older scripts/install.sh runs if present
# and the host doesn't already have a relay configured in SQLite.
already_configured=0
if "$BIN_DIR/agenthost" --json relay status 2>/dev/null | grep -q '"configured"[[:space:]]*:[[:space:]]*true'; then
  already_configured=1
fi
if [ -z "$RELAY_URL" ] && [ "$already_configured" -eq 0 ] && [ -f "$CONF_DIR/relay-url" ]; then
  legacy_relay="$(head -n 1 "$CONF_DIR/relay-url" 2>/dev/null || true)"
  if [ -n "$legacy_relay" ]; then
    echo "==> migrating relay URL from $CONF_DIR/relay-url"
    RELAY_URL="$legacy_relay"
  fi
fi

if [ -n "$RELAY_URL" ]; then
  echo "==> configuring relay: $RELAY_URL"
  "$BIN_DIR/agenthost" relay set "$RELAY_URL"
elif [ "$already_configured" -eq 1 ]; then
  echo "==> keeping existing relay configuration"
elif [ "$NO_RELAY" -eq 0 ]; then
  run_relay_setup=0
  if [ "$WITH_RELAY" -eq 1 ] || [ -n "${CLOUDFLARE_API_TOKEN:-}" ]; then
    run_relay_setup=1
  elif have_tty; then
    if confirm "Set up remote access relay on Cloudflare now (free, no domain needed)?" "y"; then
      run_relay_setup=1
    fi
  fi
  if [ "$run_relay_setup" -eq 1 ]; then
    if have_tty; then
      "$BIN_DIR/agenthost" relay setup --version "$TAG" --repo "$REPO" </dev/tty
    else
      "$BIN_DIR/agenthost" relay setup --version "$TAG" --repo "$REPO" --no-pair
    fi
  else
    echo "==> skipped relay setup (run 'agenthost relay setup' anytime to enable remote access)"
  fi
fi

echo
"$BIN_DIR/agenthost" status || true

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "note: $BIN_DIR is not on your PATH; add 'export PATH=\"$BIN_DIR:\$PATH\"' to your shell profile" ;;
esac

if [ "$MODE" = "full" ]; then
  if [ "$WAS_RUNNING" -eq 1 ]; then
    echo "==> reopening the desktop app"
    if [ "$OS_KEY" = "darwin" ]; then open "$APP"; else nohup "$BIN_DIR/agenthost-desktop" >/dev/null 2>&1 & fi
  elif [ "$OS_KEY" = "darwin" ]; then
    echo "==> done. Open AgentOS from ~/Applications (or: open \"$APP\")"
  else
    echo "==> done. Open AgentOS from your app launcher (or run agenthost-desktop)"
  fi
else
  echo "==> done. Run 'agenthost device pair' to connect your laptop desktop app or iPhone."
fi
