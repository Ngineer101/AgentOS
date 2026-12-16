# AgentOS desktop

The full control surface, built with [Rune](https://github.com/anomalyco/rune)
(pinned to `Ngineer101/rune` rev `8e403f8`, upstream `dev` `4918969` plus the
Wayland drop-move fix). It runs on the same machine as the host and talks
to it over the Unix socket; if no host is running it starts `agenthostd run`.
It can also pair with a host on another machine and reach it through the
relay (see [Remote access](#remote-access) below).

Design v2 (nano.design `dohse26rb`): one codebase, two looks. macOS gets AppKit
patterns, Linux gets GNOME / libadwaita. The look follows the OS;
`AGENTHOST_DESKTOP_LOOK=macos|gnome` picks one, so both render on one machine.
`AGENTHOST_DESKTOP_FONT="Liberation Sans"` sets the interface font to any
installed family (the look's own font fills in what it lacks).

- **Sidebar** (compact, nano page "Desktop sidebar v3"): Home (with how many
  items need you), New Session, Automations, Notes (protocol 9+) and Memory
  (protocol 19+/27) at the top, then Pinned and the workspaces (Quick tasks
  first), each a collapsible group with a "+" for a new session there; the
  newest 8 show, "Show N more" the rest. A row is one line: status, title, a
  pull request icon (green open, purple merged, red closed; the host checks
  open ones every 5 minutes with your `gh`) or automation icon and its age; a
  second line only when it needs you, failed or has agents running. A session
  whose agent finished a turn you haven't looked at has a green dot until you
  open it (remembered between launches). Hover a row for Pin and Archive (pins
  need a host on protocol 8). Search sits behind the header's magnifier
  (⌘F / Ctrl+F; Escape clears, then closes). Live sessions are numbered
  ⌘1…⌘9 (Alt+1…9), shown while you hold the key. Collapsed groups are
  remembered in `desktop.json` (`~/Library/Application Support/AgentHost/`,
  or `~/.config/agenthost/`). The host line at the bottom opens status.
- **Home** (`home.rs`, protocols 23 and 29): where the app starts. Shows what
  needs you (pending approvals, unread replies, open pull requests) above your
  usage numbers (`stats.get`, switchable between Today, Last 7 days, Last 30
  days and All time): flow strip, sessions-per-day chart, per-project
  breakdown, token usage, parallelism, autonomy and remote/off-hours activity.
- **Keyboard**: everything has a way without the mouse. ⌘K / Ctrl+K opens the
  command palette (`palette.rs`): every command, session, settings page and
  workspace, ranked as you type, each row with its keys; only what can be
  done now is listed. The commands' names, keys and availability are one
  table in `commands.rs`, which the shortcuts window (⌘/ / Ctrl+?) and the
  macOS menus read too. ⌥↑ ⌥↓ / Ctrl+↑ Ctrl+↓ pick a message in the
  transcript: Return opens its steps, C copies it, R quotes it in the
  message box, Esc lets go. Also: pin ⌃⌘P / Ctrl+Alt+P, rename F2, approve
  and don't ask again ⇧⌥⌘A / Alt+Shift+A, the model popover ⇧⌘M /
  Ctrl+Shift+M, the right panel's tabs ⌃Tab, a new or closed terminal or
  browser tab ⌘T ⌘W / Ctrl+Shift+T W, Notes ⇧⌘O / Ctrl+Shift+O, and
  Shift+Esc back to the message box from anywhere. In the terminal the
  palette is Ctrl+Shift+K on Linux (Ctrl+K is the shell's).
- **Buttons**: an action is an icon with a tooltip (its name and its keys),
  drawn by Rune in one look on both systems (`Theme::help_look`). Words stay
  on what confirms or decides: a dialog's buttons, Approve and Deny, Resume.
- **Speed**: the transcript builds only the rows near the screen (Rune
  virtual rows over `session::plan`), and finished replies are kept between
  commits. `cargo test long_transcript_commit_time -- --nocapture` prints
  what a streamed word costs with a 300-turn session open;
  `RUNE_COMMIT_BUDGET_MS=8` on a real run prints any slow commit.
- **Liquid background** (`liquid.rs`, an experiment; nano page "Liquid
  background (experiment)"): slow liquid metal at 2% behind an open session
  and Home. It is Rune's `rune-fx` liquid metal fill, drawn by a compositor
  into one effect slot under the screen; frames with no slot are Rune's own.
  It moves only while the window is in front and was used in the last three
  minutes, and is a still picture with reduced motion on or when the
  computer draws on the CPU. Settings › General › Appearance turns it off
  (`liquid` in `desktop.json`). Its look is the constants at the top of
  `liquid.rs`.
- **Session**: the transcript in a 780 pt (GNOME 800 px) column: prompts,
  Markdown replies (streaming, with Copy for tables and sections), thoughts,
  tool calls (expand for output), network host approvals (protocol 24,
  allowing for the session or permanently for the workspace on the local host)
  and tool approvals inline with Deny ⌥⌘D / Approve ⌥⌘A (Alt+D / Alt+A) and
  Always Allow (local admin only). The toolbar has a status capsule (macOS) or
  the window an approval banner (GNOME), per-session approval modes (Ask, Ask
  less, Run everything; protocol 22), and a session menu (Rename, Fork,
  Archive, etc.). Opening a session puts the keyboard in its composer. Once
  you have sent a few messages, short lines in the transcript's leading margin
  go to its first message, its latest and places between (three lines, five in
  a long session; each says where in its tooltip; ⌘↑ / Ctrl+Home and ⌘↓ /
  Ctrl+End for the ends, when the composer is empty). While the agent works
  the composer's send button stops the turn (⌘. / Ctrl+.), and messages sent
  mid-turn queue cleanly (protocol 15). You can also Resume ended/failed/archived
  sessions (protocol 20), Fork a session from its end or from an earlier
  message cursor with git file checkpoint options (protocol 28), and edit an
  earlier prompt in place to rewind the conversation and optionally restore
  pre-turn workspace files (protocol 30). The composer supports live Markdown,
  slash commands and skills (`/` picker, protocol 21), file attachments (or
  dropping files anywhere on the window; an image shows a small picture of
  itself, so pasted ones can be told apart), dictation, and model/effort/fast
  mode pickers (searchable 8-row popover); ↑ in an empty composer brings back
  your last message. Each session keeps what you typed in it while you look at
  another. Images you sent show as pictures in the transcript (hosts on
  protocol 7); click one to see it in the window, Esc to close. Files an agent
  sends you (hosts on protocol 13, `agentfile.rs`) show in its reply with what
  it said about them: a picture inline, a recording of its browser as its
  still with a play button and its length, anything else as a chip with its
  size. Clicking one saves it in Downloads › AgentOS (`$XDG_DOWNLOAD_DIR` or
  `user-dirs.dirs` on Linux) under its own name, numbered if taken, and opens
  it in the system's app (a recording in its video player); the next click
  opens the saved copy. A file that could run a program (a script, an app) is
  only shown in its folder. Dictation (⇧⌘D / Ctrl+Shift+D, or the microphone)
  writes the words into the composer as you talk; when you stop, the host
  hears the whole recording again with a more accurate model and its text
  replaces them. ↩ stops and sends that text, Esc throws the dictation away.
- **Right panel** (`panel.rs`): one trailing pane with a tab per thing it
  shows; today the terminal, the browser, the open session's changes and
  files, and its side questions (`/btw`). A
  new feature for the panel is a `PanelTab`, its entry in `panel::tabs` and
  its body in `panel::pane`. A subagent's pane takes its place while open.
- **Terminal** (⌃` / Ctrl+`, the toolbar's terminal button, GNOME's main
  menu): your login shell on the host, outside every sandbox, in the open
  session's folder (its worktree, else its workspace's; your home folder with
  no session open). "+" opens another, each a tab named for its folder or for
  what the shell calls itself; `exit` closes the tab, and the panel with the
  last one. The host owns the shell, so it runs on while the app is closed
  and the screen is drawn again from what the host kept. ⌘C/⌘V or
  Ctrl+Shift+C/V copy and paste, drag selects (double-click a word, triple a
  line), the wheel and Shift+Page Up read back, and the panel's edge drags
  (remembered in `desktop.json`). Every other key is the shell's while it has
  the focus. Only on the host's own computer: a paired connection has no
  terminal button, and the host would refuse it. `term.rs` is the emulator
  (`alacritty_terminal`, drawn with Rune's `grid`), `terminal.rs` the tab.
- **Browser** (⇧⌘B / Ctrl+Shift+B, the toolbar's globe), in `browser.rs`, for
  hosts on protocol 12: the host's Chromium for the open session's workspace
  (else the one picked for a new session, else Quick tasks), the one that
  workspace's agents drive. Sign in to a site here once and every session of
  the workspace is signed in. Its tabs are a strip (a bolt marks an agent's;
  the panel follows the open session's agent to a tab it opens), with back,
  forward, reload and an address bar (⌘L / Ctrl+L). The page is a picture the
  host sends; clicks, the wheel, keys and paste go back to it, ⌘C / Ctrl+C
  copies its selection, ⌘R / F5 reloads. A tab you open takes the panel's
  size; an agent's keeps its own and is scaled to fit. Hosts the workspace's
  network settings refused are named at the bottom, with "Sign Out
  Everywhere…" (asks first) beside them. Only on the host's own computer.
  The bridge decodes frames (`zune-jpeg`) on its own thread straight into a
  `rune::NativeSurface` (`browser::Shown`), so the UI thread never queues them.
- **Changes** (⇧⌘G / Ctrl+Shift+G, the toolbar's button in a session with a
  branch of its own) and **Files** (⇧⌘E / Ctrl+Shift+E), in `files.rs`, for
  hosts on protocol 11. Changes is everything the session's branch changed
  since it left the remote's main branch (fetched by the host first),
  uncommitted work and new files included
  (what a pull request would show), as one scrolling diff, unified or split;
  a file header's document button opens that file. Files is the session's
  whole folder as a tree with a filter; double-click or Return opens a file
  read only, coloured by language, and "Show Changes" goes back to its part
  of the diff. Both load when shown, when the agent's turn ends, and on
  Refresh. The diff, the tree and the colours are rune-kit's (`diff`,
  `Tree`, `syntax`, 80 languages), which the app already linked for
  Markdown: no new dependency. They work on a paired connection too.
- **New session** (⌘N, quick task ⇧⌘N): a sheet (macOS) or dialog (GNOME):
  workspace and login ("Claude Code · Work"); ⌘↩ starts, and you type the
  first message in the session. Picking a workspace picks its default login
  (tagged "Default"; the first session in a workspace sets it). Another login
  offers "Make … the default for …".
- **Automations** (the sidebar's Automations entry, View › Automations, or
  GNOME's main menu): sessions that start on a schedule, from a webhook
  (Sentry, GitHub, any sender) or by hand. The list shows what starts each,
  its next and last run and an on/off switch; beside it the chosen one's
  webhook URL (Copy, New URL…), last delivery, prompt and runs (click a run to
  open its session). New Automation and Edit… open the editor: workspace,
  login, prompt, schedule presets or a cron (checked by the host as you type),
  webhook sender and secret, what runs without asking, and the longest a run
  may take. Sessions that are runs show a small clock in the sidebar.
  On a host with protocol 26, New Automation starts with "Describe it": what
  you type goes to an agent in a new session, which proposes the automation
  for you to approve. "Check first" holds a shell command the host asks
  before each run (a run starts only when it prints something); the chosen
  automation shows the command, its last check and how many found nothing.
- **Notes & Memory** (`notes.rs`, `memory.rs`): **Notes** (⇧⌘O / Ctrl+Shift+O)
  keeps per-workspace ideas and todos ready to launch into a new session.
  **Memory** (protocol 27) shows each workspace's living **Brief** and **Topic
  Pages** (with inline Markdown editing and **Consolidate now**) alongside
  **History** (reversible changelog with per-page diffs and one-click Revert).
- **Archive** (⌃⌘A / Ctrl+Alt+A, the Session and "…" menus, row context
  menus, a hovered row): hides a session at once; a live one ends first (the host does it).
- **Settings** (⌘, / Ctrl+,; `src/settings/`): General (connection, appearance
  including liquid background toggle, host, sandbox, voice, relay, Re-run
  checks), Agents (logins, Sign In for Claude Code and OpenCode, profiles, and
  Model Gateways such as Vercel AI Gateway), Workspaces (network rules, extra
  hosts grouped by site, connectors, skills, workspace memory toggles, default
  login, project folders), Connectors (add with URL and token, sign in,
  defaults, built-in tool policies, Run Everything Still-Ask guards, and
  per-tool policy), Skills (inspect `SKILL.md`, warnings and files, approve,
  enable per workspace or everywhere, revoke), Devices (pair with QR and code,
  relay status and admin-only relay address editor, screen sharing policy,
  rename, revoke), Archived (search, Open read-only,
  Resume, Unarchive; archived sessions can't be deleted). They fill the window
  while open (nano pages "Desktop settings (full window)" and "Desktop
  settings v2"): the pages are rows in a sidebar where the sessions were (with
  Back on macOS, a back button in the header bar on GNOME), and Workspaces,
  Connectors and Skills use a second sidebar for their lists beside the chosen
  detail. Escape, Back or the Settings key again brings back the window as it
  was; the right panel is hidden meanwhile. Pairing a phone is a sheet (GNOME:
  a dialog) over the whole window. Not a window of their own: Rune's windows
  each own their state.
- **Keys**: the macOS menu bar (File, Session, View, Settings…) lists every
  shortcut; on GNOME, Ctrl+? opens the shortcuts window and F10 the main menu.

## Remote access

The app pairs with a host on another machine the way the CLI and the iPhone
do: there, `agenthost device pair` shows a payload and a 6-digit code; here,
Settings → General → Connection → "Pair with a Remote Host…" (or the button
on the offline screen) pastes the payload and shows the same code to compare.
The keys land in `remote.json` in the config folder (`$AGENTHOST_REMOTE` picks
the file, the same one `agenthost remote pair --state` writes), and a laptop
with no host of its own connects there at every launch — a tiny `desktop.json`
in the same folder remembers that choice, and "Use this computer" in the same
place undoes it. Install just the app on a client laptop with
`curl -fsSL https://agentos.minimalizt.dev/install.sh | sh -s -- --desktop-only`
(or `scripts/install.sh --desktop-only` from source); `--uninstall` removes it again.

A paired connection gets sessions and approvals, never policy: workspaces,
connectors, devices, relay settings, webhook automations and built-in tool policies render
dimmed with a note saying where to change them, and the host would refuse
them anyway. The offline screen says "the host may be asleep or the relay
unreachable" instead of asking after agenthostd, and offers pairing again.

```sh
cd desktop
cargo run --release
# Headless snapshots of every screen with sample data (no host needed):
AGENTHOST_DESKTOP_OFFLINE=1 AGENTHOST_DESKTOP_LOOK=macos cargo run -- --snap s.png --scene session --size 1280x800
#   See `SCENES` in `src/demo.rs` for the full list (sidebar, home, home-numbers,
#   session, session-queue, model-popover, composer-slash, network-approval,
#   notes, memory, memory-history, automations, automation-check, automation-describe,
#   terminal, browser, changes, files, settings-general, settings-agents-gateways,
#   settings-workspaces, settings-connectors, settings-skills, settings-devices,
#   settings-archived, pairing, pair-remote, offline, …)
cargo test      # drives a real in-process host through the app's model and bridge
```

It is a separate Cargo workspace because Rune is a large GPU stack and patches
several crates.io dependencies (winit, wgpu-hal, parley_engine, accesskit),
which the host and CLI should not carry.

Verified headless in both looks on macOS, and the model and bridge against a
real host (sessions, the new-session sheet, approvals through a test MCP
server, pairing through the dev relay).
