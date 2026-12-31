# Security model

The sandbox is the boundary. Agents run with their own approvals on auto, so
what keeps them in check is what the sandbox lets them reach, not a prompt
asking "may I?" before every command.

## The sandbox

Every session runs in a sandbox (bubblewrap + seccomp on Linux, Seatbelt on
macOS, via Anthropic's `sandbox-runtime` at a pinned version). It:

- can write only its workspace, its temp folder, its agent's own state and a
  shared session tools folder (where agents install helpers for themselves
  with npm, pipx, uv, cargo or go, never into your home folder);
- cannot read secrets folders, other agents' credentials or the host's data;
  your home folder is otherwise readable, so "secrets" has to mean more than
  the obvious credential folders: `~/.ssh` and friends, but also browser
  profiles (a cookie store is a live login), chat apps' tokens, shell and
  tool history, and database and cloud credential files. The list is
  `SECRET_DIRS` in `crates/host/src/sandbox.rs`. It is a list of what an
  agent may **not** read rather than a list of what it may, because an agent
  needs to see your tools' configuration to work in your repositories — so
  if you keep credentials somewhere unusual, add it there;
- has no network except the host's per-session egress proxy, which allows
  only the agent's provider hosts plus the workspace's network profile,
  resolves names itself and refuses private addresses. When a session tries
  to reach another public host, the proxy pauses and asks for your approval
  (allowing it for that session only, or adding it to the workspace on the
  desktop); private and loopback addresses are always refused without asking.

Each agent gets a host-controlled configuration (no personal MCP servers,
hooks or plugins). Nothing from the repository, such as its git hooks, runs
outside the sandbox.

## Skills

A skill is a folder with a `SKILL.md`: instructions an agent loads when a
task calls for them, and maybe scripts and reference files. Whatever it has
the agent run, runs inside the session's sandbox, so a skill is no way out of
it. But it is text the agent acts on: a skill you did not read is a prompt
injection you installed yourself, and one that updates itself can become
that later. So the host owns the list (`crates/host/src/skills.rs`):

- **Skills you installed** (`~/.agents/skills`, where `npx skills add` puts
  them, `~/.claude/skills`, `~/.codex/skills`) reach no session until you
  approve them, on the host's own computer (Settings → Skills, or
  `agenthost skill approve`). You are shown the `SKILL.md`, every file, and
  what to know first: scripts, tools it pre-approves, hooks, software it
  tells the agent to install. Approving copies the folder into the host's
  data folder and records its hash; the host refuses if the folder changed
  after you were shown it. Sessions get that copy, so a later
  `npx skills update` changes nothing until you approve what it became. An
  approved skill is enabled by default in all workspaces (including new ones),
  and can be turned off per workspace or locked on everywhere.
- **A project's own skills** (`.agents/skills` and `.claude/skills` in its
  folder) come with the project, without approval: opening a project is
  trusting it, and an agent working there can read them anyway. A workspace
  can turn them off.
- **`~/.agents/skills` is hidden from every sandbox** (for Codex, the
  folders in it that are not on), so an agent can't read a skill off the
  disk that it was not given.
- **Nothing is read through a link.** The host reads skill folders with your
  rights, outside any sandbox, and a project's are written by agents. So a
  link inside a skill is left out, folders are opened one name at a time and
  never through a link, and a project skill that is a link must lead
  somewhere inside the project.

Claude Code gets its skills as two host-built plugins that hold skills and
nothing else (`skills:<name>`, `project:<name>`), rebuilt each time the agent
starts. Codex finds skills itself and has no setting for another folder, so
the host turns off, by path, every skill it would find that is not approved,
on in the workspace and unchanged since approval: Codex reads the installed
folder, not the copy, and so gets none of a skill that changed until you
approve the change. OpenCode, Cursor and Antigravity get no skills yet.

Not covered: `~/.claude/skills` and `~/.codex/skills` sit in folders their
own agent may write (its login is there), so that agent can read an
unapproved skill there off the disk, though it is not offered it; and a
skill in `~/.agents/skills` that is a link to somewhere else (a skill your
system ships) is turned off for Codex but not hidden from it.

## Leaving the sandbox, with your approval

- **MCP connectors** are reached only through the host's gateway, which holds
  the credentials and asks before write tools by default. Connectors are
  explicitly configured per workspace — neither adding a connector nor adding
  a new workspace grants access automatically. The host fetches
  each connector's tool list again by itself (when it starts, twice a day,
  and when a server restarts), so a server's new tools arrive without
  signing in again. A new tool gets the connector's policy for its kind
  (write tools ask), a policy you set for one tool stays with that tool's
  name, and every change is written to the audit log
  (`connector.tools_changed`, with the tools added, removed and changed).
- **Installing a tool** on your computer goes only through the gateway's
  built-in `agenthost__install_tool`: you see the exact command and the
  agent's reason, and it runs as you, outside the sandbox, only after you
  approve (a registry package name and plain version only, no shell, one at
  a time, logged to the audit log).
- **Pushing**: the sandbox can't read your git credentials, so
  `agenthost__git_push` asks you to approve the exact `git push` and the host
  runs it with your credentials. The approval also shows where the remote
  really points, because a repository's own settings can send an approved
  "push to origin" somewhere else. `agenthost__create_pull_request` opens a
  pull request with your GitHub CLI after you approve its title and
  description.
- **Fetching** changes nothing on the remote, so it runs without asking —
  but only in the worktree the host made for the session, whose git settings
  the sandbox cannot write. Anywhere else (a folder the agent ran `git init`
  in, a repository inside the session's folder, a shared folder, a quick
  task) the settings are the agent's, and a fetch there asks. Git is run so
  that nothing in those settings can name a command for it to run, whichever
  folder it is: no hooks, no `sshCommand`, no credential helper or `askPass` program, no proxy
  command, no transport helper, no submodules.
  A proxy, or a certificate left unchecked, is not a command but does the
  same harm quietly: the approval names the real host while the push and the
  login git sends pass through someone else. So where the sandbox can write
  the repository's settings, a push or fetch is refused while they hold an
  `http` proxy, `sslVerify` off, a certificate authority of their own, or
  `curloptResolve` (checked before you are asked and again after you
  answer). Your own git config's proxy and certificates are untouched, and
  so are those of the repository the session's worktree came from.
- **An automation's check** is a shell command the host runs by itself, as
  you and outside the sandbox, each time the schedule fires. It is yours:
  only the desktop (admin) can set or change one, an automation that has one
  can't be edited or deleted from a phone (Run Now works there, as it asks
  the command unchanged), and it is in the audit log
  when it is set and when it fails. An agent can propose an automation with
  a check (`agenthost__create_automation`), but you see the exact command
  and only the desktop can approve it; a run of an automation can't propose
  one at all. A session can't change the command, but it may be able to
  change files in the workspace: write checks that call programs on your
  `PATH` (`gh`, `curl`, `jq`), not scripts or build files from the project,
  which would then run unsandboxed whatever an agent last wrote there. The
  repository's git hooks and fsmonitor never run in a check. What the check
  prints goes into the run's prompt, marked as data that may come from
  outside.
- **Workspace browser**: each workspace can run a headless Chromium profile
  driven by agents through `agenthost__browser_*`. It runs as the host's child
  with Chromium's own sandbox (outside the agent sandbox), routed through an
  egress proxy that enforces the workspace's network rules and blocks local
  addresses, never downloads files, and asks once per session by default
  before an agent uses it. Viewing and interacting with the browser panel
  requires the admin capability (local desktop only).
- **Session approval modes**: an interactive session can be switched from
  **Ask** to **Ask less** (pushes and pull requests run without asking;
  force-pushes still ask) or **Run everything** (host tools, connectors'
  write tools and the browser run without asking). Switching to **Run
  everything** requires a one-time confirmation on the host, and three
  host-level **Still ask** guards (force-push, secret-reading commands and
  tool installs — force-push and secrets on by default) can only be changed
  from the local desktop (admin). Runs of automations never use session
  approval modes; they follow only their automation's explicit pre-approved
  list.
- **Any other command that needs your logins** (`gh pr edit`,
  `gh issue create`, a deploy CLI) goes through `agenthost__run_command`: you
  see the exact argument list and its input, and the host runs it as you in
  the session's folder after you approve, never through a shell and never a
  program from a folder a session can write. "Always Allow" lets a prefix
  such as `gh pr edit` run without asking from then on (desktop/admin only;
  listed, and undone, under Settings → Connectors); shells, interpreters and
  build tools always ask.

## Model gateway keys

A model gateway's API key (Vercel AI Gateway) is held like a connector's
credential: in the host's secret store, never in the database, never in a
sandbox. OpenCode is configured with a placeholder key and a base URL on the
MCP gateway's internal name (`mcp.agenthost.internal/s/<session token>/ai/…`),
which only the session's egress proxy routes. The host checks the session
token, that the session's agent is one the gateway serves, and that the path
is one of the gateway's model APIs (`/v1/`, `/v3/ai/`, `/v4/ai/` for Vercel;
no `..` or encoded slashes), then drops the agent's own `Authorization`,
`x-api-key` and cookie headers, adds the real key and forwards the request to
the gateway's fixed address, streaming the answer back without its cookies.
The gateway's real host is not on the sandbox's allow list. Setting or
removing a key needs the admin capability, so a paired phone cannot. What a
gateway can't stop: a session can spend on the key as freely as on any
agent's own login, so set a budget on the key at the gateway if you want one.

## Signing an agent in from a phone

A paired phone may start an agent's sign-in (`agent.login_start`), hand over
the code its page ends with (`agent.login_code`) and cancel it. That is all
it can do with it:

- The host runs one fixed command per supported agent — `claude auth login`
  for Claude Code, or `opencode auth login opencode --standalone --method key`
  for OpenCode — as you, outside the sandbox. Nothing a client sends becomes
  part of the command; the only input ever written to it is the sign-in code
  or API key, one line, with no blanks or control characters.
- The account is whichever one is signed in to on the sign-in page (or owns
  the pasted API key), in the browser of whoever holds the phone. So a paired
  phone can change which account Claude Code or OpenCode on the host uses. It
  cannot read an existing login: Claude Code's page code is useless without
  the secret the login command holds on the host.
- The page's address goes to every connected client (so the desktop can show
  a sign-in a phone started); neither it nor the code or key is written to a
  log. The audit log records who started a sign-in and how it ended.
- A sign-in nobody finishes is stopped after ten minutes.

## Your own terminal

The desktop app's terminal is the one deliberate hole in all of the above,
and it is yours, not an agent's: a login shell the host runs as you, outside
every sandbox, with your logins, exactly as a terminal window would be.

- Only the local socket may use it. Every `terminal.*` method needs the admin
  capability, which paired devices never hold, so a phone or a paired desktop
  can neither open a terminal nor read or type into one of yours, and hears
  nothing about them.
- Agents can't reach it: a session can't connect to the host's socket, and
  the gateway offers no terminal tool.
- Opening and closing a terminal is written to the audit log (the folder, the
  shell, its process id). What you type and what it prints are not logged,
  and the output the host keeps for replay lives in memory only.

## Remote access and the relay

The host listens on no network port: local clients use a Unix socket, and
the host dials out to the relay. Phones and the host talk through the relay
over end-to-end Noise tunnels (`XXpsk3` to pair, `IK` afterwards), so the
relay forwards ciphertext it cannot read. The one exception is webhook
ingress, which the relay seals to the host in memory as it arrives (see
[relay-protocol.md](relay-protocol.md)). Configuring or disabling the relay
(`relay.set`), like pairing and revoking devices, requires the local `Admin`
capability — a paired phone or remote desktop can never redirect or turn off
the host's relay.

Release archives installed by `install.sh` are built locally via
`scripts/release.sh` (not in GitHub Actions) and verified against
`SHA256SUMS.txt` before extraction.

## Signed in-app updates (`host.update_*`)

Both the desktop app and `agenthostd` can check for and apply signed releases
from GitHub Releases when explicitly triggered by the user:

- **Dedicated release signing key:** `scripts/release.sh --publish` signs the
  merged `SHA256SUMS.txt` with a separate offline Ed25519 release-signing key
  (`~/.config/agenthost/release-signing.key`, distinct from the `tools.json`
  key). The signature covers a domain separator, the exact release tag, and
  the raw checksums file, preventing tag-swap replay attacks.
- **Upgrade-only and hardcoded source:** clients (including paired remote
  desktops and iPhones) cannot pass a URL, custom archive, or downgrade target.
  Updaters fetch only from the compiled-in repository, verify the Ed25519
  signature and archive SHA-256, require a strictly newer semver version,
  sanity-check extracted binaries, and swap them atomically.
- **Dev builds stay untouched:** self-updates are enabled only on release
  builds stamped by `scripts/release.sh`.

## Updating agent adapters (`tools.json`)

To pick up new models and adapter fixes without releasing a new `agenthostd`
binary, `agenthostd update-tools` fetches a signed manifest (`tools.json` +
`tools.json.sig`) from `https://agentos.minimalizt.dev/tools.json`:

- **Signed and pinned:** `agenthostd` verifies the Ed25519 signature over the
  raw manifest bytes against its compiled-in public key before parsing,
  enforces a monotonically increasing `revision` (rollback protection), and
  refuses manifests whose `min_host_version` is newer than the daemon.
- **Strict allowlist and integrity checks:** only `@agentclientprotocol/claude-agent-acp`
  and `@agentclientprotocol/codex-acp` may appear in the manifest. The host
  independently verifies each adapter tarball's SHA-512 integrity hash before
  installing with `npm install --ignore-scripts --save-exact`, and re-checks
  `package-lock.json` afterwards.
- **TCB stays pinned in code:** `@anthropic-ai/sandbox-runtime` is never
  updated via `tools.json`; it changes only with a reviewed host release.
  Optional `codex.extra_overrides` in the manifest may only disable Codex
  feature flags (`features.<ident>=false`).

## Push notifications

Push notifications go from the host to the relay that serves the phone's
build of the app, which passes them to Apple's APNs (or, for builds without
one, from the host straight to APNs). Their content is sealed with a key each
phone gives the host (ChaCha20-Poly1305) and opened on the phone, so Apple
and the relay see only a generic alert. The phone's APNs token goes to that
relay, never to the host.

## Reporting vulnerabilities

To report a vulnerability, see [SECURITY.md](../SECURITY.md).
