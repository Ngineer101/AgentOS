# AgentOS

A self-hosted agent host. A daemon on your own Linux or macOS machine runs
**Claude Code**, **Codex**, **OpenCode**, **Cursor** and Google's
**Antigravity CLI** (`agy`) on your existing subscriptions, each session
inside an OS sandbox. You drive it from a desktop app, a command-line client
or an iOS app; the phone reaches your machine through a relay you deploy
yourself, which only ever carries ciphertext. Your code, transcripts and
credentials stay on your machine.

The commands (`agenthost`, `agenthostd`), settings (`AGENTHOST_*`) and folders
keep the project's earlier name, agenthost.

## How it works

<p align="center">
  <img src="assets/architecture.svg" alt="How AgentOS fits together: desktop and CLI talk to agenthostd over a Unix socket; agents run in OS sandboxes behind an allow-list proxy; the host dials out to your relay, which forwards end-to-end encrypted frames to the iPhone app and other computers" width="100%">
</p>

- **The host never runs its own agent loop.** Each CLI runs as shipped,
  driven over the [Agent Client Protocol](https://agentclientprotocol.com)
  (ACP) through its pinned adapter. Your existing logins and subscriptions
  are used as they are.
- **The sandbox is the boundary.** Each session runs in bubblewrap + seccomp
  (Linux) or Seatbelt (macOS) via Anthropic's `sandbox-runtime`. It can write
  only its workspace and its own state, can't read your secrets or other
  agents' logins, and reaches the network only through a per-session proxy
  that allows the agent's provider plus the hosts you allow (and asks you
  before reaching anything else). That's why agent approvals can be left on
  auto.
- **Anything that needs your credentials asks you first.** MCP connectors,
  `git push`, opening pull requests, installing tools and other commands that
  need your logins go through the host, which shows you exactly what will run
  and waits for approval (on the desktop or your phone).
- **Skills are yours to approve.** A skill you installed (`npx skills add`)
  reaches a session only after you have read and approved it, as the copy
  taken then; a project's own skills come with the project.
- **The host listens on no network port.** Local clients use a Unix socket.
  For remote access the host dials out to the relay; phones pair by QR code
  and talk to the host over end-to-end Noise tunnels the relay can't read.
- **Everything is logged on the host.** Sessions are an append-only event log
  in SQLite, so clients can disconnect and catch up without gaps.

More detail: [using AgentOS](docs/usage.md),
[security model](docs/security.md),
[relay protocol](docs/relay-protocol.md).

## Setup

### 1. Install (Linux or macOS)

Pick your install mode explicitly (no Rust toolchain or repo clone needed for release builds; pass `--from-source` to compile from source):

```sh
# This computer (host daemon, CLI and desktop app)
curl -fsSL https://agentos.minimalizt.dev/install.sh | sh -s -- --full

# Remote server (headless host daemon and CLI only; skips desktop and screen-relay, enables systemd linger)
curl -fsSL https://agentos.minimalizt.dev/install.sh | sh -s -- --server

# Client laptop (desktop app only, to pair with a remote host)
curl -fsSL https://agentos.minimalizt.dev/install.sh | sh -s -- --desktop-only
```

Prerequisites for a host (`--full` or `--server`): Node 22+ and the agent CLIs you want to use, installed and logged in. On Linux, the installer checks for `bubblewrap`, `socat` and `ripgrep` (and offers to install them and persistently allow unprivileged user namespaces on Ubuntu 24.04+). After starting `agenthostd`, it offers to deploy your Cloudflare Worker relay and pair your first device right away.

To build from source instead (needs [Rust](https://rustup.rs) 1.85+):

```sh
git clone https://github.com/Ngineer101/AgentOS.git && cd AgentOS
scripts/install.sh            # build and install the host, CLI and desktop app (--server for headless)
agenthost status              # sandbox health, agents, login state
```

Both installers put `agenthostd` and `agenthost` in `~/.local/bin`, download the pinned ACP adapters and sandbox runtime (`agenthostd install-tools`), and start the host at login (systemd user service on Linux, launch agent on macOS). Re-run to update; `--uninstall` removes binaries and services while keeping your data. To try things without installing, use `scripts/dev.sh` (`--fresh` for a throwaway data folder).

### 2. Your first session

```sh
agenthost workspace add ~/code/myproject --profile packages
agenthost run ~/code/myproject claude "Summarise this repo"
agenthost chat ~/code/myproject codex         # interactive
```

Or open the desktop app (`agenthost-desktop`, or AgentOS in your
Applications on macOS) and press ⌘N / Ctrl+N.

### 3. Remote access (optional)

If you didn't deploy the relay during install, run one command on the host (uses Cloudflare's OAuth device login so it works over headless SSH too, on the Workers Free plan):

```sh
agenthost relay setup         # signs in, deploys the Worker, connects the host, and shows a pairing QR/link
```

You can also point the host at an existing relay (or turn it off) anytime without restarting or rebuilding:

```sh
agenthost relay set wss://agenthost-relay.<your-subdomain>.workers.dev
agenthost relay status
agenthost relay off
agenthost device pair         # shows a QR code and pairing link (or use Settings → Devices on the desktop)
```

Any paired device — the iPhone app, the CLI (`agenthost remote pair`), or the
desktop app on another computer (Settings → General → Connection) — gets
sessions and approvals through the relay, never policy: management stays on
the host's own screen (or via SSH CLI on a server).

See [docs/usage.md](docs/usage.md#remote-access) for
the CLI and desktop pairing in one place, and [relay/README.md](relay/README.md) for what the relay stores and logs. No
Cloudflare account? `agenthostd dev-relay` runs one locally for testing.

### Local releases

Release binaries (`agentos-host-*`, `agentos-desktop-*`, `AgentOS-*.dmg`, and the pre-bundled `agentos-relay.tar.gz`) are built locally — never in GitHub Actions — and published to GitHub Releases via `scripts/release.sh` (using `packaging/Dockerfile.linux-release` for portable Ubuntu 22.04 glibc Linux builds and native macOS builds).

### 4. The iOS app (optional)

There is no App Store build; you build it yourself on a Mac with Xcode,
XcodeGen and rustup. See [ios/README.md](ios/README.md), including the
optional push-notification setup (needs a paid Apple Developer account).

## Development

```sh
scripts/dev.sh                                           # build + run host and desktop together (--fresh, --fake)
scripts/ci.sh                                            # run CI checks for what your branch changed (--all for everything)
cargo test --workspace                                   # unit + integration tests
AGENTHOST_TEST_TOOLS=<data-dir>/tools cargo test -p agenthost-host --test m3_escape   # sandbox escape suite
cd desktop && cargo test                                 # desktop model and bridge
cd relay && npm test                                     # relay tests
AGENTHOST_ACP_TRACE=1 agenthostd run                     # log raw ACP traffic per session
```

## Contributing

This is a personal project, shared so you can run it and adapt it. The best
way to make it your own is to **fork it and change your fork**. If you'd like
to help this project, a **detailed issue** (what you did, what you expected,
what happened, your platform and versions) is more useful than a pull
request. See [CONTRIBUTING.md](CONTRIBUTING.md). Please report security
problems privately, as described in [SECURITY.md](SECURITY.md).

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. Unless you explicitly state
otherwise, any contribution intentionally submitted for inclusion in this
work by you, as defined in the Apache-2.0 license, shall be dual licensed as
above, without any additional terms or conditions.

AgentOS is an independent project, not affiliated with or endorsed by
Anthropic, OpenAI, Cursor, Google or the makers of OpenCode. Product names
belong to their owners.
