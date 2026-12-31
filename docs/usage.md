# Using AgentOS

The [README](../README.md) covers setup. This page covers the rest. Everything
here works from the desktop app too; the CLI is shown because it's shorter to
write down.

## Workspaces and sessions

```sh
agenthost status                              # sandbox health, agents, login state
agenthost workspace add ~/code/myproject --profile packages
agenthost run ~/code/myproject claude "Summarise this repo"
agenthost chat ~/code/myproject codex         # interactive
agenthost run ~/code/myproject claude "What's wrong here?" --attach crash.log
agenthost voice download                      # local speech model for voice input (once)
```

A workspace's `--profile` decides what its sessions may reach on the network
besides the agent's own provider: any of `packages`, `github` and `web`
(comma-separated), or `agent-only` for nothing else. When a session tries to
reach another public host, the egress proxy pauses and asks you (on the
desktop or your phone): approving lets that session reach it, and on the
desktop you can also allow it permanently for the workspace. Local and private
addresses are always refused.

Useful session actions, from the apps or the CLI:

```sh
agenthost session resume <id>                 # start an ended, failed or archived session again with its conversation
agenthost session handoff <id> <agent>        # carry it on with another agent (or agent:profile); the new one is told what came before
agenthost session fork <id>                   # branch into a new standalone session (--cursor <id>, --clean or --checkpoint)
agenthost session btw <id> "Quick question"   # side question (/btw) without interrupting the turn
agenthost session config <id>                 # show or change model, effort, fast mode
```

- **Approval modes** (per session, in the desktop or iPhone session menu):
  **Ask** (default), **Ask less** (pushes and pull requests run without
  asking; force-pushes still ask), or **Run everything** (host tools,
  connectors and the browser run without asking except the host-level **Still
  ask** guards — force-pushes and secret-reading commands by default, plus
  optional tool installs — configured on the desktop). Automation runs ignore
  session approval modes and follow their automation's own list.
- **Edit and rewind**: in a live session on the desktop or iPhone, edit an
  earlier message in place to rewind the conversation (and optionally restore
  workspace files to their pre-turn git checkpoint) and send the replacement.
- **Slash commands**: type `/` in the message box on the desktop or iPhone to
  pick the agent's own commands and the session's enabled skills.

Antigravity is a standalone binary, not one of the pinned tools: install it
with `curl -fsSL https://antigravity.google/cli/install.sh | bash` (or set
`AGENTHOST_ANTIGRAVITY_BIN`), then sign in once with the command
`agenthost status` shows. On Linux that is
`DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent agy acp --login`: sessions
can't reach your keyring, so the login has to be kept in Antigravity's own
folder (`~/.gemini/antigravity-cli`). Sessions see that folder and its
conversations, not your plugins, MCP servers, hooks or skills in
`~/.gemini/config`.

## Skills

Skills are folders of instructions agents load when a task calls for them.
Install them as you would anywhere, in your own terminal:

```sh
npx skills add vercel-labs/agent-skills      # into ~/.agents/skills
```

No session gets a skill you installed until you approve it, in Settings →
Skills or here:

```sh
agenthost skill list                          # what is installed, and each one's state
agenthost skill show agents:seo-audit         # its warnings, files and SKILL.md
agenthost skill approve agents:seo-audit      # shows it, then asks (on in all workspaces by default)
agenthost skill off agents:seo-audit myproject # turn off in one workspace
agenthost skill on agents:seo-audit myproject # turn back on in one workspace (or --everywhere)
agenthost skill revoke agents:seo-audit
```

Once approved, a skill is enabled by default in all workspaces (including new
ones) and can be turned off per workspace. Sessions get the copy the host took
when you approved. After
`npx skills update` the skill shows as changed: Claude Code sessions keep the
approved copy, Codex sessions get none, until you approve the change.
Changes apply to sessions started (or restarted) afterwards.

A project's own skills (`.claude/skills`, `.agents/skills` in its folder)
need no approval; turn them off for a workspace with
`agenthost workspace set myproject --project-skills off`. In Claude Code your
skills are named `skills:<name>` and the project's `project:<name>`. Codex
loads `.agents/skills` only. OpenCode, Cursor and Antigravity get no skills
yet. See [security.md](security.md#skills) for why it works this way.

## Quick tasks

No project needed? Use the built-in **Quick tasks** workspace: each session
gets a fresh, empty folder of its own, and open web lets the agent look things
up on any public site (local and private addresses stay refused). Switch open
web off on the desktop's Workspaces screen, or with
`agenthost workspace set quick --profile agent-only`.

```sh
agenthost run quick claude "What changed in the latest Rust release?"
```

## New projects from the phone

The phone can turn a folder inside your project folders (default `~/Code`)
into a workspace, or create a new one there. Only the desktop chooses those
folders (`agenthost project roots --set ~/Code,~/Work`);
`agenthost project ls|use|new` does the same from the CLI.

## Several logins for one agent

Several subscriptions of one agent (a work and a personal Claude account,
say)? Give each its own config folder, as you would with `CLAUDE_CONFIG_DIR`,
`CODEX_HOME`, or `XDG_DATA_HOME` for OpenCode (Cursor: Linux only,
`XDG_CONFIG_HOME`; Antigravity: not yet), and add it as a profile. New sessions then pick it,
here as `agent:name`, on the desktop and the phone from the agent list:

```sh
agenthost agent add claude work --config-dir ~/.claude-work
agenthost agent list                          # shows the login command if needed
agenthost run ~/code/myproject claude:work "Summarise this repo"
```

A profile's folder is writable only to sessions that use it and hidden from
every other session, like the other agents' logins.

## Open models through a gateway

To use open models (Kimi, GLM, Qwen, DeepSeek and others) as coding agents,
give the host a [Vercel AI Gateway](https://vercel.com/docs/ai-gateway) API
key. OpenCode is the harness: its sessions then list the gateway's models
under `vercel/…` in the model menu, and OpenCode needs no login of its own.

- **Desktop app:** Settings → Agents → Model Gateways → **Add Key**.
- **Command line** (the key is read from stdin, not your shell history):

```sh
agenthost gateway set vercel        # paste the key, press Enter
agenthost gateway list
agenthost run ~/code/myproject opencode "Summarise this repo"
agenthost gateway rm vercel
```

The key stays on the host's computer, in its secret store. Sessions are given
a placeholder; the host adds the real key to each model request on its way
out, so neither the agent nor anything it runs can read it. Only the desktop
app at the computer (or the CLI) can set or remove it; a phone sees that a
gateway is set up, not the key. A replaced or removed key applies at once,
running sessions included; a session started before the gateway was set up
needs starting again to list its models.

## Signing an agent in from your phone

An agent's login runs out now and then, and its own login command wants a
browser on the computer. For **Claude Code** and **OpenCode** you can sign in
from wherever you are:

- **iPhone:** Settings → Agents, tap the login (the ones with an arrow), or
  tap **Sign In** under a session that failed for want of a login. For Claude
  Code, open the sign-in page in Safari, sign in, copy the code the page ends
  with and paste it back. For OpenCode, open `https://opencode.ai/auth`, copy
  an API key and paste it back.
- **Desktop app:** Settings → Agents → **Sign In** (or **Sign In Again**).
  For Claude Code the page opens in your browser and finishes by itself (and
  the panel takes a code too, for when the page shows one); for OpenCode it
  asks for the API key.

The host runs the agent's own login command (`claude auth login` for Claude
Code, `opencode auth login opencode --standalone --method key` for OpenCode,
in the login's own config folder for a profile) and types the code or key into
it. It waits ten minutes, keeps neither the page's address nor the code/key,
and one sign-in per login runs at a time. A session that failed stays failed:
start a new one (or resume it) after signing in. Codex, Cursor and Antigravity
still need their login command run on the computer (`agenthost status` shows
it).

## Remote access

Run `agenthost relay setup` on the host to deploy the Cloudflare Worker relay to your own Cloudflare account (Workers Free plan is enough; uses OAuth device login so it works over headless SSH as well) and connect the host immediately. You can also set, change or clear the relay URL anytime without restarting the host (`agenthost relay set wss://<your-relay>`, `agenthost relay off`, or Settings → Devices → Relay on the host's desktop app), then run `agenthost device pair` to show a QR code and pairing link.

To try it without Cloudflare: `agenthostd dev-relay` and
`agenthost relay set ws://127.0.0.1:8787` (or `--relay-url ws://127.0.0.1:8787`); `agenthost remote pair '<qr payload>' --state phone.json`
pairs the CLI as a device, and `agenthost --remote phone.json …` runs any
command through the relay. The desktop app pairs too: Settings → General →
Connection → "Pair with a Remote Host…" (or the button on its offline
screen) pastes the same payload, shows the 6-digit code to compare, and from
then on the laptop starts sessions and answers approvals through the relay —
pairing once, reconnecting on its own, keeping its keys in `remote.json`
(`$AGENTHOST_REMOTE` to choose the file, the same one the CLI's `--state`
writes). A paired app gets no policy rights by design: workspaces,
connectors, skills, devices, relay settings and webhook automations are read-only over the tunnel
and stay managed from the host's own desktop (or CLI over SSH). On a computer that only
connects, install with `curl -fsSL https://agentos.minimalizt.dev/install.sh | sh -s -- --desktop-only` (or `scripts/install.sh --desktop-only` from source) to get the app without a host,
CLI or background service.

## Notifications

The iPhone app can notify you when a session needs your approval (and, if you
ask, when an agent finishes its turn or a session fails). Turn them on while
pairing or in Settings → Notifications; there is nothing to set up on the
host.

While you are at the desktop app, the phone stays quiet: the app already
shows what a notification would say. "At the app" means its window is in
front and you have typed, clicked or moved the pointer in it in the last
three minutes. Switch to another window, walk away or close the app and
notifications reach the phone again. There is no setting for this.

Apple accepts notifications for an app only with the APNs key of the team
that signs it, so the relay of whoever publishes the app holds that key and
passes notifications on to Apple
([relay/README.md](../relay/README.md#push-notifications-if-you-publish-the-ios-app)).
If you build the app yourself under another team and run no such relay, the
host sends to Apple itself with your team's key (`.p8`): the phone asks for
it once per host, or run `agenthost push setup --key AuthKey_XXXXXXXXXX.p8 --team-id <TEAM ID>`.

What a notification says is encrypted to the phone; Apple (and the relay)
only see "A session needs you". `agenthost push status` and `agenthost push
test` show and check it, and say in words what to fix; see also
[If no notification arrives](../relay/README.md#if-no-notification-arrives).

## Notes

A note is an idea or a todo kept with a workspace until it's ready to start:
something that needs more thought before an agent works on it. Notes are
plain text, and the first line is the title. Add them on the desktop (Notes
in the sidebar, or New Note Here on a workspace), on the phone (the note
button at the top of the session list, or a long press on a workspace), or:

```sh
agenthost note add "Rate-limit pairing attempts
Back off after 5 failed handshakes a minute." -w ~/code/myproject
agenthost note ls                               # open notes, by workspace
agenthost note done <id>                        # or reopen, edit, rm
```

When a note is ready, Start Session opens the New Session sheet in the note's
workspace, and the new session opens with the note's text in its message
box, to edit before you send it. The note lists the sessions started from it,
and archiving one of them marks the note done. Otherwise only you mark a note
done. Notes live on the host, so the desktop, the CLI and every paired phone
see the same ones; a note never runs anything by itself.

## Workspace memory

Each workspace keeps a living Markdown notebook of timeless project knowledge
that every session there can use, whatever the agent: one short **Workspace
Brief** (standing rules, key invariants, and top gotchas) plus up to 15
**Topic Pages** (decisions and their reasons, testing/CI rules, external
services).

- **New sessions start lean**: every session receives the **Brief** and a
  one-line **Topic Index** (progressive disclosure). Agents read full topic
  pages on demand with `agenthost__memory_read` or search with
  `agenthost__memory_search`.
- **Immediate in-session updates**: when you ask an agent to remember
  something, state a standing rule, or it discovers a major project trap, it
  updates the relevant page immediately with `agenthost__memory_write` (with
  **Undo** on the tool card).
- **Automatic batch consolidation**: after ~5 substantive ended sessions
  accumulate, the host consolidates cross-session patterns in a read-only
  sandbox — merging updates and pruning stale notes against the current
  repository. You can also trigger **Consolidate** anytime from Memory.
- **Reversible changelog**: there is no per-session approval inbox. Every
  change (auto-consolidation, agent update, or manual edit) is recorded in
  **History** with page diffs and one-click **Revert**.
- Memory and auto-consolidation are on by default per workspace and can be
  toggled in Workspace Settings.

```sh
agenthost memory ls -w myapp                                   # Brief + Topic Pages
agenthost memory ls -w myapp "push relay"                      # search pages
agenthost memory read testing-ci -w myapp                      # print full page
agenthost memory save brief -w myapp --body "- Keep CI fast"   # update brief
agenthost memory save testing-ci -w myapp --title "Testing & CI" --summary "CI rules" --body "…"
agenthost memory rm testing-ci -w myapp                        # delete page (reversible)
agenthost memory history -w myapp                              # changelog
agenthost memory revert mrev_…                                 # revert a revision
agenthost memory consolidate -w myapp                          # consolidate now
```

Memory pages live on the host, next to your sessions, and never go into the
repository. Agents with a memory of their own, like Claude Code, keep using
it alongside. See [docs/workspace-memory.md](workspace-memory.md) for the full
design.

## Changes, files and browser

In a session, the desktop app's right panel has tabs for **Changes**, **Files**,
**Browser**, **Terminal** and side questions (`/btw`).

- **Changes** (⇧⌘G or Ctrl+Shift+G) shows everything the session changed since
  its branch left the remote's main branch (`origin/main`, fetched first, so it
  doesn't matter if your local `main` is behind): commits, work it hasn't
  committed and new files, the same as a pull request from it would show. A
  repository without a remote compares with the branch your workspace has
  checked out. Switch between unified and split, fold a file by its header, and
  open a file from the button in its header.
- **Files** (⇧⌘E or Ctrl+Shift+E) is the session's whole folder: filter by
  name, double-click or press Return to read a file with its language's
  colours. Nothing here edits anything.
- Both Changes and Files reload when the agent finishes a turn; Refresh asks
  again. A diff over 4 MB leaves whole files out and says so, a file over 1 MB
  shows its first megabyte, and a binary file shows only its size. A session
  that isn't in a git repository (a quick task) has Files but no Changes. Both
  work on paired desktops too.
- **Browser** (⇧⌘B or Ctrl+Shift+B, local desktop only) is a per-workspace
  Chromium driven by agents through the gateway's `agenthost__browser_*` tools
  (including screen recordings sent back to your chat). Sign in to a site here
  once and every session of that workspace shares it; its traffic goes through
  an egress proxy enforcing the workspace's network rules. Set
  `AGENTHOST_BROWSER` to pick a specific Chromium binary.

## Terminal

The desktop app has a terminal in its right panel, for the commands you'd
otherwise switch to another window for: the toolbar's terminal button, or
Ctrl+` (the key under Escape). It runs your login shell on the host, as you
and outside every sandbox, starting in the open session's folder (its
worktree, or its workspace's folder), or in your home folder when no session
is open. "+" opens another; each has its own tab.

The host owns the shell, not the app: quit the app and a build keeps
running, open it again and the terminal shows what it printed (the last
megabyte). Typing `exit` closes the tab, and the panel with the last one.
Stopping the host ends its terminals.

Copy and paste are ⌘C and ⌘V on macOS and Ctrl+Shift+C and Ctrl+Shift+V on
Linux (Ctrl+C stays the shell's); drag to select, double-click for a word.
The wheel, or Shift+Page Up, reads back through ten thousand lines. Drag the
panel's edge to make it wider.

A terminal is only for the app on the host's own computer. A paired desktop
or phone gets none: the host refuses it. `AGENTHOST_TERMINAL_SHELL` picks a
shell other than your login one.

## Automations

An automation is a saved session that starts by itself: on a schedule
(routine maintenance, upgrading dependencies), when a webhook arrives (a
Sentry alert to investigate), or when you press Run Now. Each run is an
ordinary session, so its transcript is the run's output; the run list shows
when it ran, why, how it ended and the agent's last words. The newest run's
session stays open for follow-up questions until the next run starts. Set
them up on the desktop (Automations in the sidebar), on the phone (Settings →
Automations; schedules and Run Now, not webhooks, checks or pre-approved
tools), by describing what you want to an agent (below), or:

```sh
agenthost automation add "Upgrade dependencies" -w ~/code/myproject -a claude \
  --cron "0 3 * * 1" --auto-approve create_pull_request,git_push \
  --prompt "Upgrade dependencies, run the tests, open a pull request."
agenthost automation ls                         # next run, last result
agenthost automation run <id> --wait            # now, and print the summary
agenthost automation runs <id>                  # history; each run names its session
```

Schedules are cron in this computer's time (at most every 5 minutes). The
host only runs while the computer is awake: a time missed by up to 12 hours
runs once when it's back, an older one is recorded as skipped. A run still
going after its time limit (60 minutes by default) is stopped, and a
scheduled run is skipped while the previous one is still going. An
automation may let its runs open pull requests and push their own branch
without asking (desktop only; a force-push still asks); anything else asks as
usual, and your phone gets 12 hours to answer instead of 10 minutes.

### Checks: look often, start an agent only when there is work

A schedule without a check starts an agent every time it fires, which is
wasteful for "is CI still green?". Give the automation a **check** (desktop
or `--check`; not for webhooks, which have filters): a shell command the host
runs first each time, with no agent involved.

- It prints nothing: there is nothing to do. No session starts and nothing is
  spent. No run is recorded either; the automation shows when it last looked
  and how many checks in a row started nothing.
- It prints something: a run starts, and the agent gets the output where the
  prompt says `{{check.output}}` (or after the prompt). The same output does
  not start a second run, so something that stays broken is looked at once;
  "Run again for the same output" turns that off.
- It exits with an error or takes longer than a minute: the check failed. That
  is recorded as one failed run, not one every time it fails again.

```sh
agenthost automation add "Fix failing CI" -w ~/code/myproject -a claude --cron "*/5 * * * *" \
  --check "gh run list --branch main --limit 1 --json databaseId,conclusion,url --jq '.[] | select(.conclusion==\"failure\") | \"\\(.databaseId) \\(.url)\"'" \
  --prompt "CI failed on main: {{check.output}}. Find the cause, fix it, open a pull request."
```

The check runs by `sh -c` in the workspace's folder, **as you and outside the
sandbox**, so `gh` and your other logins work. It is your own command, like a
line in your crontab: only the desktop (or the command line on the host) can
set or change one, and an automation that has one can't be edited or deleted
from a phone. A phone can press Run Now on it, as on any automation. The check isn't asked while a run of the automation is
still going. Run Now asks it too, and starts a run for whatever it prints.

### Describe it instead of filling in the form

Tell an agent what you want and it sets the automation up. On the desktop,
New Automation starts with **Describe it**: type "every 5 minutes, see if CI
on main failed; if it did, fix it and open a pull request", pick the workspace
and agent, and a session opens in which the agent reads the repository, works
out the schedule, a check and the prompt, and tries the check. You can ask
for the same in any session, on any device ("make this a nightly
automation").

The agent can only propose (`agenthost__create_automation`). You get one
request showing all of it: when it runs, the check's exact command, the
prompt, what its runs may do without asking. Nothing is saved until you
approve, and no approval mode skips the question. A proposal with a check or
pre-approved tools can be denied from the phone but approved only on the
desktop, the same rule as making one by hand. Webhook automations are still
set up in the form, since their secret and URL go to the sender. Afterwards
the automation is an ordinary one: edit it under Automations.

### Webhooks

Webhooks (desktop only) come in through your relay: each webhook automation
gets a URL `https://<your-relay>/v1/hook/<relay id>/<hook id>`. The relay
seals each request to the host the moment it arrives, keeps it (sealed, for
up to a day) until the host has it, and answers the sender at once; the host
checks the sender's signature, filters and dedupes, then starts a run. This
is the one place the relay sees plaintext: the request while it seals it, in
memory, on your Cloudflare account (see
[relay-protocol.md](relay-protocol.md#webhooks)).

For Sentry:

1. Connect the Sentry MCP connector (Settings → Connectors) and switch it on
   for the workspace, so runs can read the issue.
2. `agenthost automation add "Investigate Sentry alerts" -w ~/code/myproject -a claude --webhook sentry --secret <client secret>`
   (or New Automation → Webhook → Sentry on the desktop) and copy its webhook URL.
3. In Sentry: Settings → Developer Settings → Custom Integrations → New
   Internal Integration. Paste the URL as the Webhook URL, turn on **Alert
   Rule Action**, save, and copy its Client Secret into the automation.
4. In the alert rules you want investigated, add the action "Send a
   notification via" your integration.

Issue alerts, new issues and metric alerts (not resolved ones) start a run;
the same issue starts at most one run a day. Alert text is passed to the agent
as untrusted data, never as instructions. GitHub webhooks (`--webhook github`,
signed with the webhook's secret) and any other sender (`--webhook generic`,
optionally with a bearer token) work the same way; the payload is attached to
the run as `webhook.json` and fields can go in the prompt as
`{{payload.some.field}}`.

## Debugging

```sh
AGENTHOST_ACP_TRACE=1 agenthostd run          # log raw ACP traffic per session
```

The installed host logs to `<data dir>/logs/host.log` (Linux:
`~/.local/share/agenthost`, macOS: `~/Library/Application Support/agenthost`).
