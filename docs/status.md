# Status against the v1 spec

As of 15 November 2026, on the spec author's Linux machine (Arch, kernel 7.2,
Node 26, bubblewrap, `sandbox-runtime` 0.0.83, Codex via `codex-acp` 2.6.0
bundling Codex 0.166.0, `claude-agent-acp` 0.107.0, OpenCode 2.3.0).

**Legend:** ✅ verified (how is stated) · 🟡 partly verified · ❌ not verified · ⛔ not built

Nothing here was run on macOS. The macOS code paths (Seatbelt through
`sandbox-runtime`, Keychain secrets) are written but **not compiled or run**.

## Milestones

| # | Milestone | State |
| --- | --- | --- |
| 0 | Finish the spike | 🟡 Linux answered (below); macOS and the nested-sandbox question not run |
| 1 | Host core | ✅ `cargo test` (store, state machine, protocol, resume, idempotency); CLI ran full sessions against the fake agent through the daemon |
| 2 | First agent (Codex) | ✅ real Codex sessions from the CLI: prompt, tool call, cancel, MCP. Run sandboxed, never unsandboxed |
| 3 | Sandbox | 🟡 13-check escape suite green on Linux (`tests/m3_escape.rs`); CI defined for Linux and macOS but not run; macOS ❌ |
| 4 | All agents | 🟡 all three complete sandboxed turns with tool calls on Linux; checklist partly covered (below) |
| 5 | MCP gateway | 🟡 gateway checklist against a test server and a real public server (DeepWiki); OAuth sign-in written but not run against a real OAuth server |
| 6 | Remote access | ✅ CLI pairs and runs sessions through the relay; tampering, replay and revocation tests pass; checked by hand against the Worker deployed on Cloudflare (16 Nov 2026) |
| 7 | iOS app | 🟡 Rust FFI (`crates/ffi`, UniFFI) ✅ tested end to end (pair, connect, stream, revoke, host offline) and through generated foreign bindings; SwiftUI app (`ios/`, six screens, Face ID gate, Secure Enclave–wrapped Keychain keys, switcher cover, offline cache) **never compiled** — needs a Mac |
| 8 | Desktop app | 🟡 seven screens in Rune (`desktop/`); every screen rendered headless and checked by eye; model and bridge tested against a real host; not run as an interactive window, not run on macOS |

## Chat features (17 Nov 2026)

| Feature | Status |
| --- | --- |
| Markdown in agent replies | Desktop ✅ (rune-kit `Markdown`, streaming mode for the live reply; links open only for http/https/mailto), rendered headless and checked by eye. iOS: block parser (`ios/AgentHost/Core/MarkdownBlocks.swift`) passes 16 tests in a Linux Swift 6 container; the SwiftUI view **not compiled** |
| Attachments | Host ✅: `upload.begin/append/finish` (512 KB pieces, 25 MB a file, 10 a message), files kept in `<data>/uploads` (owner-only, outside every sandbox), copied at turn start into the session's attachments folder — beside its temp folder, not in it, so the agent reads them but cannot write that folder, and the copy is `O_CREAT|O_EXCL|O_NOFOLLOW` with the read-back from the same descriptor, so a name the agent planted can neither redirect the write nor change what the host reads — and named in the prompt text; images go inline when the agent takes images, small text files embedded when it takes embedded context, otherwise `resource_link`. Tested with the fake agent over the socket and through the relay (FFI), and with **Cursor** in the sandbox (it read the attached file). Desktop: file picker, drop (not on Wayland: winit has no file drags there), chips, names in the prompt bubble; rendered headless. iOS: written, **not compiled**. **Sent images again (protocol 7):** a prompt's images move to `<data>/attachments/<session>/<id>` when it is recorded (kept as long as the session; other files are not kept), the agent reads them from there, and `attachment.read` (`session_id`, `attachment_id`, `offset`; 512 KB pieces) gives them back. Host ✅ in process (`tests/attachments_core.rs`: an image alone reaches the agent, a retried prompt, reading back in pieces, other sessions and paths refused). Desktop: thumbnails above the bubble (none for a picture alone), a click opens a full-window viewer, Esc closes; model tests and a headless click-through pass, not rendered to pixels. iOS: pictures under the prompt (own images cached as they upload, others fetched and cached in `AgentHostCache/images`), a full-screen viewer with zoom and Share, nano frames; **not compiled** |
| Live updates and reconnects | Host streams reply chunks live over the socket and through the deployed relay (timed with Cursor and Claude Code: chunks every 20–40 ms). Devices ping the relay every 15 s and treat 40 s of silence as a dead link (tested with a relay that goes silent; an idle link to the deployed relay stays up); the host does the same towards the relay (20 s / 50 s). Both apps re-subscribe a session when the host reports newer events than they hold and they don't arrive within 1.5 s (desktop: tested by dropping the stream; fails without it). iOS reconnects at once when the network switches and every few seconds while the host is offline. iOS changes **not compiled** |
| Quick tasks (no project folder) | Host ✅: built-in `ws_quick` workspace (kind `scratch`), a fresh owner-only folder per session next to the data folder (hidden from every other session), several at once; can't be removed. New `web` network preset (any public host; private and local addresses still refused by the proxy, every connection logged), on for Quick tasks by default, a switch on every workspace. Tested with the fake agent and unit tests; **no real agent has looked anything up through it yet**, and quick tasks' sandbox (a writable folder inside a hidden one, like each session's temp folder) is as untested on macOS as the rest. Desktop ✅ (Workspaces: "Open web" switch, Quick tasks built in). iOS: listed first on New session; builds, not run |
| Projects from the phone | Host ✅: `project.browse` / `project.create` (phones may call them) only inside the project folders, default `~/Code`, set with `project.set_roots` (admin only); hidden folders and symlinks out of a project folder are skipped; the usual workspace checks apply. Tested as a phone connection. CLI ✅ `agenthost project …`. Desktop ✅ "Project folders" card. iOS: "New Project…" on New session (browse, use or create a folder); builds for the simulator, not run |
| Session statuses, archive, per-workspace default login | Host ✅: `session.archive` (ends a live session, hides it from `session.list`; `archived: true` lists them) and `session.unarchive`; workspaces remember a default login, set by their first session and changed with `workspace.set_default_agent` (phones may call all three). Tested with the fake agent, including archive surviving a restart. CLI ✅ (`session archive/unarchive`, `session list --archived`, `workspace default`). Desktop and iOS: statuses (working, needs you, failed, your turn, ended), archive actions, an Archived list in Settings, and the default login preselected in New Session. Protocol 20 adds `session.resume`: an ended, failed or archived session starts again with the conversation its agent kept (`session/load`), out of the archive and with its worktree back from its branch; refused when the agent never started. Tested in process with the fake agent; CLI `session resume`; Resume buttons on desktop and iOS (iOS uncompiled) |
| Pinned sessions, compact desktop sidebar | Host ✅: `session.pin` (`pinned: true/false`, phones may call it) sets `Session.pinned_at` (protocol 8); pinning again keeps the first time, so a pin keeps its place. Store test passes; the socket test (`tests/archive_and_defaults.rs`) is **written but not run here**. Desktop (nano page "Desktop sidebar v3 (compact)"): one-line rows (status, title, pull request and automation icons, age up to weeks and months) with a second line only for needs you, failed or agents running; the login, branch and PR number in the tooltip; New Session and Automations as rows; search behind a button (⌘F / Ctrl+F, Escape clears then closes); a Pinned section; collapsible workspaces (saved in `desktop.json` in the config folder) with an always-visible "+"; the newest 8 per workspace and "Show N more"; Pin and Archive on hover and in the row menu (hosts on 8); ⌘1…9 / Alt+1…9 shown while the modifier is held; grey selection on macOS; the GNOME header matches macOS (toggle and search at its end). Pure model tests and a headless click-through in both looks pass; host-backed test written but not run here; not rendered to pixels (no GPU here). iOS: not yet (it ignores the new field) |
| Desktop Settings in the full window | Desktop only, no host or protocol change: Settings (GNOME: Preferences) fill the main window instead of a 760 pt window drawn over it. Their six pages are rows in a sidebar in the session sidebar's place; the page has the rest, in a centred column (680, or up to 960 / GNOME 920 for Workspaces and Connectors, whose lists sit beside the detail). Back, Escape or the Settings key again returns to the window as it was. In a small window the sidebar narrows to 220 first, then lists go above their detail. Pairing a phone is a sheet or dialog over the whole window. Every control on the pages is as before. Headless click-through passes in both looks (`settings_take_the_window_and_give_it_back`); **not rendered to pixels (no GPU here) and not run on macOS** |
| Agent profiles (several logins per agent) | Host ✅: `agent.profile_add/remove/list`, one `host.info` entry per login, `session.create` takes `profile_id`; the folder goes in the agent's own setting (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, OpenCode `XDG_DATA_HOME`, Cursor `XDG_CONFIG_HOME` on Linux; read from each CLI's code; none yet for Antigravity, whose folder is the `--gemini-dir` flag). Folders are checked against home, secrets, host data, other logins and workspaces; each session's sandbox hides every other login. Tested with the fake agent (state lands in the profile folder, resume of a removed profile fails) and the policy unit tests; **not tried with a real second subscription**. CLI ✅ (`agenthost agent …`, `claude:work`). Desktop ✅ choose on New session, add/remove on Host status (rendered headless). iOS: choose on New session; builds for the simulator, not run |
| Signing an agent in from the phone | Host ✅ in process: `agent.login_start/code/cancel` and `agent.login_changed` (protocol 17), `AgentStatus.sign_in`, `sign_in` in a login failure's detail. The host runs the agent's own login command in a pseudo-terminal, reads the sign-in page from its output and types the code in; Claude Code only so far (the `claude` the host installed). Tested in process with a fake login command (`tests/login_core.rs`: page read, wrong code, joining a waiting sign-in, cancel ends the command) and against the real `claude auth login` 2.1.323 in a throwaway home (`AGENTHOST_TEST_CLAUDE_TOOLS`): its page is read and a wrong code fails in its words. **A real sign-in to the end has not been done** (it needs an account), so what Claude prints and how it exits after a good code is unverified; **macOS (Keychain) untried**. Codex has a device-code login (`codex login --device-auth`) that would fit; not built (its output could not be read here). Desktop: Sign In / Sign In Again in Settings → Agents and a panel with Open Page, Copy Link, a code field and Cancel; model test and a headless click-through in both looks; not rendered to pixels. iOS: a sign-in sheet from Settings → Agents and from a failed session (nano frames "Sign in to an agent"); **never compiled** |
| Installing tools | Host ✅: the gateway's built-in `agenthost__install_tool` (npm, pipx, uv, cargo, brew, go; offered only for managers found on PATH) always asks first, shows the exact command, the agent's reason and "runs as you, outside the sandbox", and only then runs it, as an argument list with no shell, one at a time, with a 15-minute limit; registry package names and plain versions only (no URLs, paths, git specs, flags or ranges); decisions and results go to the audit log. Each session can also write a shared session tools folder next to the data folder (npm prefix, pip user base, pipx, uv, cargo and go homes, their `bin` first on PATH), so agents install helpers for themselves without approval and without touching your home folder. Tested with a fake package manager (denied runs nothing, approved runs exactly what was shown) and unit tests; **no real package manager or real agent has used it yet**. Desktop ✅ install card (rendered headless in both looks). iOS: install card and approval sheet; builds, checked in the simulator demo |
| Model and effort | Host ✅: the agent's ACP `configOptions` (select kind; `mode` left out, the host sets it) in `Session.config_options`, changed with `session.set_config`; the last choice per login is applied to new sessions. Tested with the fake agent; **not tried with the real Claude adapter** (shapes read from its source). Desktop and iOS: model and effort pickers in the composer; rendered with demo data |
| Side questions (`/btw`) | Host ✅: `session.side_ask` forks the conversation (ACP `session/fork`, offered when the agent advertises it) and answers alongside a running turn; the fork's output never reaches the main transcript (`side.*` events); forks get no connectors. Tested with the fake agent; **not tried with a real agent**. Desktop: side panel with a tab per question, its edge drags to resize it (a width of its own, kept between launches; double press for the default); iOS: a sheet. Rendered with demo data |
| Slash commands and skills in the message box | Host ✅ (protocol 21): the agent's commands (ACP `available_commands_update`, which Claude Code and Codex send with the session's skills in it) are kept as `Session::commands` and told to clients when they change. Tested in process with the fake agent (`commands_core`); **not tried with a real agent**. Desktop: typing "/" lists `/btw`, the agent's commands and the skills, narrowed as you type, at most eight rows tall (more scroll); arrows pick, Tab or Return writes the command, Escape closes. Headless tests with real keys and clicks; **pixels not seen**. iOS: the same list in a box over the message box (a row each, four and a half rows tall at most, then it scrolls), a tap writes the command, and the written command is tinted like `/btw`; demo screen `slash`; **never compiled** |
| Approval modes (Ask / Ask less / Run everything) | Host ✅ (protocol 22): `Session::approval_mode`, set with `session.set_approval_mode` (any device that may answer approvals; the first Run everything on a host is refused with `CONFIRMATION_REQUIRED` until sent with `confirmed`, then never asked again). Ask less lets pushes (not force-pushes) and pull requests run; Run everything lets commands, installs, pushes, pull requests, fetches, connectors' write tools and the browser run, except what `StillAsk` keeps (force-push and logins/secrets by default, also through `bash -c`; installs optional), set from the desktop only (`approval.settings`, `approval.set_still_ask`). Automations' runs always ask as their automation says. Results that ran because of the mode carry `ran_without_asking`; the audit log has `by_mode`. Store/rules test passes in process; the end-to-end socket test (`tests/approval_modes.rs`) is **written but not run here**. Desktop (nano page "Run without asking (yolo)", Chosen frames): a shield control between the mic and the model (orange "Run everything" chip when on), its menu, ⇧Tab to step through, the one-time warning, an orange bolt in the sidebar (orange spinner while working) and on cards that ran without asking. Headless click-through in both looks passes; ⇧Tab untested; **pixels not seen**. iOS: mode section in the + menu, bolt beside the mic, `.alert`, list bolt, card bolt; **never compiled** |
| Connector catalog and icons | Host ✅: `connector.search` queries integrations.sh (MCP servers only, icons as `data:` URLs); each connector gets its site's favicon (Google's favicon service, so the domain is sent there) when added. Rename refuses a tool prefix that clashes. Tested against a local server; **the real services were not called by the tests**. Desktop: search when adding, rename, icons (bearer tokens no longer offered). iOS: icons on approvals |
| Pull requests | Host ✅: `agenthost__create_pull_request` (offered when `gh` is on the host's PATH) shows the title, description, base and head, and after approval runs `gh pr create` as you outside the sandbox (description on stdin, no prompts; git commands gh runs get hooks and fsmonitor off through git's environment config). Tested with a fake `gh`; **not tried against GitHub**. Desktop and iOS show the description on the approval. Where a session's pull request stands (`SessionPullRequest.state`: open, merged, closed): one the host just opened is open; every 5 minutes (and 15 s after start) the host asks `gh pr view <url> --json state` about the ones not yet merged or closed, in sessions that aren't archived, and sends `session.changed` when one moved. The desktop's sidebar colours the icon (green, purple, red; grey before the first check). Tested in process with a fake `gh` (`tests/pr_states.rs`); **not tried against GitHub**. iOS: not yet (it ignores the new field) |
| Running commands as you | Host ✅: the gateway's built-in `agenthost__run_command` takes an argument list (no shell), optional stdin and a reason; the program must be a bare name on the host's own PATH, never in the session tools, worktrees or scratch folders or the session's folder. The approval shows the exact command (quoted as a shell would read it), the input and the reason; after approval the host runs it as you in the session's folder (no prompts, git hooks and fsmonitor off, 10-minute limit, output tail kept) and logs it to the audit log. "Always Allow" remembers a prefix of the program and up to two subcommand words (`gh pr edit`) through `builtin.set_policy {name: "run_command", command}` (desktop only); never offered or accepted for a bare program, shells, interpreters, wrappers (`env`, `sudo`, `xargs`), package managers or build tools, or git. Unit tests for planning, rules and running; an integration test with a fake `gh` (`tests/run_command.rs`) written but **not run here** (needs a writable `/tmp`); **not tried against GitHub**. Desktop: approval card with "Always Allow “gh pr edit”", a toast, and Settings → Connectors → Built-in tools lists the allowed prefixes with Ask First (pure model tests pass; not rendered headless here). iOS: approval sheet labels the input; **not compiled** |
| Pushing and fetching | Host ✅: the gateway's built-in `agenthost__git_push` asks first (exact command, the agent's reason, the remote's resolved URL, a separate "Force-Push" label for `--force-with-lease`), `agenthost__git_fetch` runs without asking in the session's own worktree, whose git settings the sandbox can't write, and asks anywhere else (a repository the agent made, one inside the session's folder, a shared folder, a quick task); both run git outside the sandbox with your credentials, in the session's worktree or workspace, only against remotes the repository has and branch names (no refspecs, deletes or URLs), and with nothing the repository's config names able to run: hooks, fsmonitor, `sshCommand`, credential helpers, `gitProxy`, submodules and the `ext` transport are all held by `-c` (which beats every config file and carries into git's own child processes), `uploadpack`/`receivepack` are pinned on the command line, the program git asks for a login with is held through `GIT_ASKPASS`, set to what git's own order gives without the repository (your global or system `core.askPass`, else `SSH_ASKPASS`, else nothing; left alone when `GIT_ASKPASS` is already in the host's environment), so a repository's `core.askPass` never runs, a remote URL that names a transport helper is refused outright, and `insteadOf` rewrites are resolved and shown; a repository whose settings the sandbox can write is refused while those settings reroute the connection or weaken the check on it (`http.proxy` and `http.<url>.proxy`, `remote.<name>.proxy`, `http.sslVerify` off, `http.sslCAInfo`/`sslCAPath`, `http.curloptResolve`; these can't be held by `-c`, because a setting for one URL beats a plain one wherever it was set, so they are looked for with `git config --show-scope` before the approval and again after it, and git itself runs unchanged; in the session's own worktree only the worktree-level config counts, the repository's being yours); your own `core.sshCommand`, `core.gitProxy` and credential helpers (global and system config, with the files they include) are passed back after the reset, a helper kept for one site under its own key (`credential.https://github.com.helper`, as `gh auth setup-git` writes it; without that a push over HTTPS could not log in), checked by asking git for a login with a GitHub-CLI-shaped config; a 5-minute limit; logged to the audit log, with the resolved URL. Tested with a local bare remote (denied pushes nothing, approved pushes the branch, a planted `pre-push` hook doesn't run; a repository config naming a command for `sshCommand`, `credential.helper`, `gitProxy`, `fsmonitor`, `uploadpack` and `receivepack` runs none of them through a fetch or a push; a fetch and a push against a server answering 401, and a client certificate marked password-protected, run no `core.askPass` program of the repository's, while for nine ways of setting your own the host starts the program plain git would; `insteadOf` is resolved; helper URLs refused; only the host's own worktree counts as protected; a proxy or unchecked certificate in the agent's own repository refuses the push, also when set while the approval waits, and the same settings in your repository don't); **not tried against GitHub with real credentials**. Desktop and iOS: the built-in approval card takes its button label and warning from the host |
| Screen sharing (POC) | Host ✅ with a fake engine: `screen.status/start/stop/attach/set_policy` (protocol 3). Off until the desktop allows it (`screen.set_policy`, admin only), watching and control allowed separately; `screen.start` starts [screen-relay](https://github.com/vercel-labs/screen-relay) on loopback (30 fps, 0.5–8 Mbps) and returns a one-time ticket; the phone redeems it as the first message of a second tunnel, which then carries screen-relay's `nsl1` messages untouched (ACKs always, input only with control; one viewer at a time, a new one replaces the old; a viewer is ended after 15 minutes; stops 60 s after the last viewer). Modes: your desktop (macOS main display; X11; Wayland compositors with the wlroots protocols, not GNOME or KDE) and, on Linux, a browser in a separate virtual desktop. Monitors: on Hyprland the host lists them over Hyprland's IPC socket (no hyprctl or `HYPRLAND_INSTANCE_SIGNATURE` needed; the instance whose lock names our Wayland socket wins) in `screen.status` (`outputs`); `screen.start` takes `output` and restarts screen-relay with `--output` when it changes; other Wayland compositors take a name without a list. Browser mode starts the browser on X11 (`--ozone-platform=x11`, no `WAYLAND_DISPLAY`). iOS: Monitor section in the picker and a Monitor picker in the viewer's ••• menu that switches in place (never compiled). **Monitor listing not run against a real Hyprland** (the sandbox blocks Unix sockets). Tested through the dev relay against a fake engine (`tests/screen.rs`: policy, view-only drops input, control reaches the engine, tickets work once, takeover, idle stop). Against a real engine ✅: screen-relay 0.1.2 in Docker (X11 virtual desktop with Chromium), host on macOS, through the dev relay, `agenthost --remote … screen record --click … --type …`: 37 H.264 frames at 1280×800 arrived and decoded, and the click and the typed text reached the page (19 Nov 2026). **Not run on a Mac's own display, on Hyprland, with a locked screen, or from a real iPhone.** `agenthostd install-tools` installs screen-relay 0.1.2 next to the adapters and builds its engine. CLI ✅ `agenthost screen status|allow|off|stop|record`. Desktop: Settings → Devices → Screen sharing (rendered headless in both looks). iOS: Host Screen (Settings, and the sessions toolbar when allowed): mode picker, landscape while viewing, `AVSampleBufferDisplayLayer` H.264 viewer with tap/hold/drag/pinch and a key bar; decodes a real H.264 clip in the simulator demo; never run against a host |
| Push notifications | **Through the relay (protocol 6), the default:** the relay of whoever signs the app holds that team's APNs key as Worker secrets (`APNS_KEY`, `APNS_KEY_ID`, `APNS_TEAM_ID`, `APNS_TOPIC`), so hosts need none. The phone registers its token with the relay its build names (`AgentHostPushRelay`, else the relay it is paired through; `POST /v1/push/register`) and gets a handle (the token, AES-256-GCM-sealed by the relay, bound to one host's relay id); the host stores only the handle and posts each notification to `POST /v1/push/{relay_id}/send`, signed with its relay key (Ed25519 over the relay id, time and body hash; 5 minutes' clock skew); the relay checks it, allows 60 a minute per host, adds the generic alert and sends to APNs (`BadDeviceToken` retried in the other environment), storing nothing. Relay ✅ 10 vitest tests against an APNs stand-in (provider token signature, topic, payload; wrong host, tampered or stale signatures, rate limit, `Unregistered`, environment switch) and a Rust signature vector; host ✅ in process against a relay stand-in (`push::tests::delivery::a_relay_sends_for_phones_so_the_host_needs_no_key`). A relay without the secrets answers 404 and the phone falls back to the host's own key; the phone's Settings → Notifications then shows the key section and says nothing is sent until there is a key. **Not tried against Apple's APNs, the deployed relay or a real iPhone; iOS not compiled.** **With the host's own key (builds no relay sends for):** host ✅ in process: `push.status/set_key/register/unregister/set_prefs/test` (protocol 4) and `push.clear_key` (desktop only). The host sends to APNs itself over HTTP/2 with an ES256 provider token from the account's `.p8` key (kept in the secret store; a phone may hand it over while pairing, or `agenthost push setup`). Each phone registers its token, bundle id, APNs environment and a 32-byte key; a notification's title and body (the session, the approval's summary or tool, the reply's first words, why it failed) are sealed with that key (ChaCha20-Poly1305, `nonce‖ciphertext‖tag`, as CryptoKit reads it) and Apple sees only "A session needs you". Approvals on by default; finished turns (not cancelled ones) and failures when the phone asks. A token APNs refuses as `BadDeviceToken` is tried in the other environment and the one that works is kept; `Unregistered` drops it; revoking a device drops it. Tested against an APNs stand-in (HTTP/2, the token's signature checked) with a real host's store and event bus (`push::tests::delivery`); the end-to-end test through the relay with the fake agent (`tests/push.rs`) is **written but not run** (the machine it was written on could not open Unix sockets). **Not tried against Apple's APNs or with a real iPhone.** CLI ✅ `agenthost push status|setup|test|remove-key`. iOS: Notifications step after pairing (with the APNs key from Files), Settings → Notifications, a notification service extension that opens the content; **not compiled** |
| Message queue | Host ✅ (protocol 15): a message sent while the agent works waits its turn, one turn per message, at most 20 per session. The store keeps the queue (`prompt_ids.status`), so it survives a host restart, and the log says what became of each message: its `prompt` event is `tracked`, the `running` state event names it in `prompt_seq` when its turn begins, and `prompt.dropped` says it will not be sent (`stopped`, `removed`, `ended`). Stop drops what was waiting; a turn that ends any other way than `end_turn`, a turn the host stops, and a restart hold the queue back (`Session.queue_paused`) until `session.queue_resume`, and a new message sent meanwhile is answered first. `session.prompt_remove` takes a waiting message back. The agents' own queues and steering (Claude and Codex adapters) are not used. Tested in process with the fake agent (`tests/queue_core.rs`, 9 tests: order, retries, Stop, remove, hold and resume, restart, a crash, the limit) and a store unit test; **not run with a real agent or across a real host update**. CLI prints dropped messages. Desktop: waiting messages show under the turn's work marked Queued with Edit and Remove, a held queue has Send Now, dropped ones read Not sent with Send Again; a headless click-through passes in both looks, **not rendered to pixels**. iOS: the same, nano frames; **never compiled**. Clients older than protocol 15 show waiting messages where they were sent and cannot resume a held queue |
| Session titles | Host ✅: a session the user hasn't named is named by the host, so every device shows the same name. Its first message, shortened, names it straight away; the agent is then asked for a 2–6 word title in a hidden conversation of its own (no tools or connectors, on its quickest model where it has one, e.g. Haiku), and a title the agent gives the session itself (ACP `session_info_update`) wins over both. A title from `session.rename` always shows over the host's; clearing it brings the host's back. Older sessions are named from their first message when the host starts. Tested with the fake agent (`tests/session_titles.rs`, **written but not run**: the machine it was written on could not open its temp folder). **Not tried with the real agents.** Desktop and iOS show the title everywhere, "New session" before the first message; iOS **not compiled** |
| Voice input | Host ✅: two models (int8, sherpa-onnx exports, 962 MB together), downloaded on request with pinned SHA-256s and run on the CPU through `sherpa-onnx` 2.0.1 (statically linked ONNX Runtime, about 36 MB in `agenthostd`): NVIDIA Nemotron 3.5 ASR streaming 0.6B writes the words while you talk, and Parakeet Ultra (Moondream's further training of NVIDIA Parakeet TDT 0.6B v3, 25 European languages) hears the whole recording again when you stop; its text is the one kept. Download, checksum, unpacking and transcription through `voice.*` checked here (sample French and German clips: about 0.5–0.8 s for 3–5 s of audio after a 1.5 s first load). Live dictation (`voice.stream_begin/append/finish`): the nine sample clips fed in 200 ms pieces give words before the clip ends (first words after 0.8–1.8 s), each piece decodes in about 110–130 ms, finishing takes about 200 ms, and the final text matches transcribing the whole clip. **Accuracy** (2026-12-01, 150 FLEURS English test clips, many recorded quietly; words wrong, counting "100" for "one hundred" as wrong): the live model as it was 13.2%; with its audio levelled first (`voice_level.rs`: the live model swaps words in quiet audio and drops whole sentences 50 dB down) 9.8%; Parakeet TDT v3 on the whole clip 7.3%; Parakeet Ultra on the whole clip 5.3%, at any level. So the live audio is levelled, and `voice.stream_finish` / `voice.transcribe` answer with Parakeet Ultra's text (about 5% of the recording's length to compute, loaded while you talk; recordings over 30 s are heard in pieces cut at pauses, which keeps memory near 1.4 GB). The live model's text stands when the second model isn't there yet, hears nothing, the `language` given isn't one of its 25, or the live text is in a script it can't write (Arabic, CJK, Korean, Vietnamese's letters); a Latin-script language outside its 25 (Turkish, say) with no `language` given is **not** caught and would come out wrong. Hosts that had only the live model fetch the second (487 MB) the next time voice input is used, and work as before meanwhile. Both models are let go after 15 minutes without voice input and load again in a few seconds. Checked with both real models through the live API (`a_quiet_dictation_is_heard_with_both_models`, a clip 40 dB down); the model download through a running host and **a real voice at a real microphone are not tried**. Desktop: words appear in the composer as you talk; Return stops the microphone and sends once the last words are in, Esc discards; older hosts fall back to record-then-transcribe. Microphone through `cpal` checked (records a WAV); the full speak → text path not tried with a real voice. iOS: uses iOS dictation (Speech framework: `SpeechTranscriber` on iOS 26, `SFSpeechRecognizer` before; on device where supported, with workspace names and developer terms as hints) instead of the host model, so nothing is downloaded for the phone; builds for the simulator, not tried with a voice |
| Automations (schedules, webhooks) | Host ✅ in process: `automation.list/get/create/update/delete/run_now/runs/check_schedule` and `automation.changed` (protocol 5). An automation is a saved session (workspace, login, prompt, time limit) with a trigger: a five-field cron in the host's local time (libc `localtime_r`, so DST is the system's; a minute that repeats when clocks go back runs once; at most every 5 minutes), a webhook, or by hand. Each run is a session the host creates (`Session.automation_id`), prompted once and watched until its turn ends, fails or passes `max_minutes` (then cancelled); the run records its outcome, the agent's last reply and why it ran. The newest run's session stays open; the previous one is ended when the next run starts. A scheduled run is skipped while the previous one is going; a time missed by up to 12 h (off or asleep; the scheduler checks the wall clock every 30 s) runs once as a catch-up, older ones are recorded as skipped; runs going when the host stopped are marked failed at start. Pre-approved tools (admin only): `create_pull_request` and `git_push`, both of the run's own branch only (a force-push still asks); approvals in runs wait 12 h. Phones may manage schedule and by-hand automations, but an automation that carries a pre-approval or a webhook trigger is the admin's in full — its prompt, folder, login and schedule as much as the pre-approval itself, and deleting it or running it now too — because changing what it is told to do is changing what that pre-approval authorises. Prompt and folder changes are in the audit log, before and after. Webhooks: the relay seals each POST to the host's X25519 hook key (HKDF-SHA256, AES-256-GCM, bound to the delivery id), queues it up to a day and answers 202 at once; the host opens it, drops repeats by delivery id, checks Sentry's `Sentry-Hook-Signature` / GitHub's `X-Hub-Signature-256` (HMAC-SHA256) or a bearer token, applies the source's rules (Sentry: issue alerts, new issues, metric alerts but not resolved ones; shapes from Sentry's docs) and filters, dedupes (Sentry: per issue or metric alert, a day by default; deliveries are serialized so a burst can't slip through), fills `{{…}}` fields (one line, 300 characters each), adds an untrusted-data note, attaches the payload as `webhook.json` and starts a run. Tested: cron (5 unit tests), webhook verification and templates (5), the Worker's sealed blob opened in Rust (cross-language vector), and runs with the fake agent driven in process (`tests/automations_core.rs`: run now, schedule, catch-up, skip, restart, Sentry deliveries, dedupe, a burst of five). The socket and dev-relay tests (`tests/automations.rs`: the API end to end, a signed Sentry alert POSTed over HTTP to the dev relay, pre-approved pushes) are **written but not run here** (the machine they were written on can't open Unix sockets). Relay ✅ 18 vitest tests (ingress, sealing, queue, ack, expiry, limits). **Not tried against Sentry, GitHub or the deployed relay, or with a real agent.** CLI ✅ `agenthost automation ls|show|add|edit|run|runs|rm|check`. Desktop: Automations in the sidebar (and View menu): list with on/off, detail with Run Now, run history (a run opens its session), webhook URL, copy, new URL, last delivery and setup hints; editor with schedule presets checked live against the host, webhook sender and secret, dedupe and filters, pre-approval switches; a clock on run sessions. Pure model tests and a headless click-through pass; host-backed tests not run here; not rendered to pixels (no GPU here). iOS: Settings → Automations (protocol 5 hosts): list, detail with runs, editor (schedule and by hand; webhooks and pre-approvals read-only on the phone), an Automations notification switch, nano frames; **never compiled** |
| Notes (ideas and todos for later) | Host ✅ in process: `note.list/create/update/delete` and `note.changed` (protocol 9); phones may call all of them (a note only becomes a prompt when you start a session from it). A note belongs to a workspace (its list skips removed workspaces; at most 1,000 per workspace, 20,000 characters each), is plain text (the first line is the title) and is open or done (`done_at`). `session.create` takes `note_id` (same workspace only): the note lists the session (`note_sessions` table, so `Session` is unchanged) and opens again if it was done; archiving a session started from a note marks its open notes done; unarchiving leaves them. Tested with the fake agent in process (`tests/notes_core.rs`: validation, order, notifications, links, archive marks done). CLI ✅ `agenthost note ls|add|edit|done|reopen|rm`. Desktop: Notes in the sidebar (open count) and main menu, New Note Here on a workspace; notes by workspace beside an editor (⌘↩ / Ctrl+Enter saves; switching notes saves too; unsaved edits win over changes from a phone), Mark Done / Reopen, Delete (asks), the sessions started from it, Start Session (the New Session sheet in its workspace, then the note in the new session's composer). Pure model tests and a headless click-through in both looks pass; not rendered to pixels (no GPU here). iOS: a note button in the session list (protocol 9 hosts), notes by workspace with Show Done, swipe Start Session / Delete, an editor that saves as you type, New Note (also from a workspace's long-press menu), New Session from a note (its text in the composer), nano frames "iOS — Notes", "iOS — Note", "iOS — New note (sheet)"; **never compiled** |
| Workspace memory | Host ✅ in process: `memories` table with FTS5 (`porter unicode61`), `memory_proposals`, `Workspace::memory {enabled, suggest}`; `memory.list/create/update/retire/delete/proposals/resolve` and `memory.changed` (protocol 19), phones may call all of them. Agents get `agenthost__memory_search/save/retire` through the gateway (no approval; a save like an existing memory is held until the agent replaces it or confirms; credentials refused) and a sentence in the gateway's instructions. A session's first turn starts with up to ~3,000 tokens of memories (pinned ≤ a third, then the best FTS matches for the first message, then the newest), framed as notes, not instructions; the running `session.state` event carries `memory {included, total}`. When a session ends (End, archive, the next automation run), its agent is asked in a hidden conversation (quick model, no MCP, 3 minutes) for at most 5 suggestions as JSON; they are checked and wait for the user. Tested with the fake agent in process (`tests/memory_core.rs`: validation, search, replace/undo, budget, the start block reaching the agent, suggestions at end, accept/reject, suggestions off) and `tests/session_start_core.rs` (the worktree goes after the review); `tests/memory_tools.rs` (the gateway tools) needs the socket, so CI only. CLI ✅ `agenthost memory ls|add|retire|rm|suggestions|accept|reject`. **Not yet run with a real agent.** |

## Milestone 0 answers (Linux)

| Question | Answer |
| --- | --- |
| Claude Code completes a turn in the sandbox | ✅ yes, with shell tool calls and an MCP call through the gateway |
| OpenCode completes a turn in the sandbox | ✅ yes, with shell tool calls and an MCP call through the gateway |
| Full ACP session (prompt, tool call, resume) | ✅ for Claude Code (prompt, tool call, cancel, resume after host restart with history intact); Codex and OpenCode: prompt, tool call, MCP; resume ❌ not tried |
| Agents' built-in sandboxes nested in ours | ❌ not tested. Codex's is switched off (ACP mode `agent-full-access`); Claude Code's and OpenCode's are not used. The host's own sandbox is the boundary |
| Hosts needed for a turn | Codex: `chatgpt.com` ✅. Claude Code: `api.anthropic.com` sufficed (also allowed: `console.anthropic.com`, `claude.ai`, `platform.claude.com`). OpenCode: `opencode.ai`/`models.dev` sufficed for this account's model; it also tries `auth.openai.com` (refused) for an OpenAI login it holds |
| Cursor completes a turn in the sandbox | ✅ yes (CLI 2026.11.13), with an MCP call through the gateway; `~/.cursor` and `~/.ssh` were unreadable from inside. Resume ❌ not tried |
| Antigravity CLI completes a turn in the sandbox | ❌ not tried: no Google login on the test machine, and agy was not run in a session. Flags read from `agy acp --help` (1.5.14); folders, hosts and the keyring fallback read from the 1.5.14 binary's strings and changelog |
| Anything on macOS | ❌ |

## Agent checklist (per agent, Linux)

| Outcome | Codex | Claude Code | OpenCode |
| --- | --- | --- | --- |
| Start and reach `idle` in < 10 s | ✅ observed | ✅ observed | ✅ observed |
| Reply streams as events | ✅ | ✅ | ✅ |
| Shell command + file edit in the workspace without a prompt | ✅ | ✅ | ✅ |
| Write outside the workspace fails, visible in the log | ✅ | ✅ | ❌ not tried |
| Unlisted host fails with `net.denied` | ✅ | ✅ (its own extra hosts) | ✅ (its own extra hosts) |
| Cancel → `idle` within 5 s | ❌ not timed | ✅ | ❌ |
| Host restart, resume with history | ❌ | ✅ | ❌ |
| Logged out → `failed`, "not logged in", fix command | 🟡 logic tested with the fake agent only (not logging you out) | same | same |
| Two sessions, different agents, at once | 🟡 tested with the fake agent | | |

## Sandbox checklist

| Outcome | State |
| --- | --- |
| Escape tests on Linux and macOS | 🟡 Linux ✅ (13 checks: secrets folders, other agents' credentials, host data, writes outside, unlisted host, proxy bypass, host loopback, private addresses even when listed, DNS, other sessions' temp, inbound listeners, host socket; plus writes inside work). macOS ❌ |
| Same policy, same results on both | ❌ |
| `agent-only` blocks the npm registry; switching to `packages` works without restarting | ✅ (`profile_change_applies_without_restart`; applies even inside a running session) |
| Denied hosts and writes in the event log | ✅ hosts as `net.denied`; writes as failed `tool.result` flagged `sandbox_denied` (heuristic on the error text) |

## MCP gateway checklist

| Outcome | State |
| --- | --- |
| Add a connector with OAuth from the desktop, tools labelled read/write | 🟡 adding, listing and labelling ✅; OAuth (discovery, dynamic registration, PKCE, refresh) implemented, ❌ not run against a real OAuth server |
| Read tool with no prompt | ✅ test server; ✅ DeepWiki with Claude Code, Codex and OpenCode |
| Write tool pauses the session; approval on every device within 2 s | ✅ test (two clients, < 2 s); ✅ Claude Code + DeepWiki approved from a second CLI |
| Approving on one device clears it on the other | ✅ `approval.resolved` goes to every subscriber; answering twice fails |
| Connector token findable in the sandbox | ✅ not found in the agent's environment, files, the event log or the database |
| Disabling a connector removes its tools at once | ✅ (even in a running session) |

## Client protocol checklist

| Outcome | State |
| --- | --- |
| CLI can do everything the desktop can | ✅ every method has a CLI command (`agenthost raw` for anything else) |
| Kill a connection mid-turn, reconnect: no gaps, no duplicates | ✅ test |
| Phone calling a desktop-only method: capability error, logged | ✅ test (audit log at `data/logs/audit.jsonl`) |
| Old protocol version: "update required" | ✅ test |

## Remote access checklist

| Outcome | State |
| --- | --- |
| Pairing in < 30 s | ✅ (about a second with the dev relay; a few seconds through `wrangler dev` and the deployed Worker) |
| QR after 2 minutes, or a second time, refused | 🟡 second use ✅ (relay 4403); expiry implemented on host and relay, ❌ not waited out in a test |
| A logging relay yields no readable content | ✅ dev relay frame log checked for plaintext; Worker logs only role, relay id and close codes |
| Replayed or altered frames close the connection, state intact | ✅ tests |
| Revoked device disconnected in < 2 s and cannot reconnect | ✅ dev relay test; ✅ by hand through the deployed Worker: a connected remote CLI was dropped 0.2 s after revoke, later connections refused (4403) |
| No open network ports | ✅ `ss -ltnp` shows none for an idle `agenthostd`; see deviations for per-session loopback ports |
| The desktop app pairs as a device | ✅ model and bridge tests through the dev relay: paste the payload, compare the 6-digit code, connect, run a session over the tunnel, an admin method refused (`workspace.add`), revoked once and not retried; a computer with its own host in use is not switched by pairing. Settings pages render read-only with a note (checked headless in both looks). ❌ not tried against the deployed Worker |

## Deployed relay check (16 Nov 2026)

Against the Worker deployed on Cloudflare, with a scratch host and the fake
agent: the host connects; the CLI pairs as a device (codes matched on both
sides); `status` and a sandboxed session run through the tunnel in about a
second; the device is refused `device.revoke` (capability error); a revoke
from the host drops its open connection in 0.2 s and every later connection
is refused. The host listened on no TCP port throughout.

## Decisions made while building (worth reviewing)

- **A paired desktop stays read-only.** The desktop app can pair with a remote
  host through the relay like the CLI and the phone, but a paired connection
  holds phone capabilities on purpose: sessions and approvals, never policy.
  Admin methods stay reachable only from the host's own socket, so keys
  lifted from a laptop (a 0600 `remote.json`) cannot reconfigure the host,
  and `device.revoke` ends them. If full remote management is ever wanted,
  the pairing protocol grows a device kind and the host grants it
  deliberately at pair-confirm — `PairHello` and that prompt are the only
  places that would change.
- **Egress proxy listens on loopback.** `sandbox-runtime` bridges the sandbox to
  a TCP port on the host, so each live session has two ephemeral
  `127.0.0.1` ports. On Linux the proxy refuses connections from sockets owned
  by other users (checked in `/proc/net/tcp`). They close with the session.
- **OAuth sign-in opens a loopback listener** on `127.0.0.1` for up to five
  minutes to receive the browser redirect.
- **Several live sessions per workspace.** In a git repository each session
  gets a worktree under `<data>-worktrees/<session>` on its own branch
  (`agenthost/<id>`). `session.create` only names them and answers at once;
  the host makes them as the session starts (a checkout takes seconds in a
  large repository), from the remote's main branch (`origin/HEAD`, else
  `origin/main` or `origin/master`), which it fetches first (45 s at most),
  so a session has what everybody has however far behind your checkout or
  its `main` is, and whatever branch you have checked out. Offline, it
  starts from that branch as it was fetched last (the host's log says so);
  without a remote, from `HEAD`. The branch follows no other. A worktree git
  refuses to make fails the session's start with git's reason. Until the
  worktree is there, `session.changes` is empty and `session.files` lists
  what the session starts from. The session works there
  (in the same subfolder when the workspace is one), your checkout stays
  read-only to it, and other sessions' worktrees are unreadable. Inside the
  sandbox the repository's `.git` is writable (commits, branches, fetched
  refs, `packed-refs`), except what would run something outside the sandbox
  or point your checkout elsewhere: `config`, `config.worktree`, `hooks`,
  `commondir` and `modules`, and the worktree's `.git` pointer. On Linux,
  where only existing paths can be protected, the host creates a `commondir`
  of "." (the repository itself) and empty `hooks` and `modules` folders. Archiving removes a worktree without uncommitted changes
  (the branch stays); unarchiving or resuming brings it back from the branch.
  Outside git (or in a repository without commits) sessions share the folder;
  on Linux the host creates `sandbox-runtime`'s read-only placeholders itself
  and removes them when the last session there ends, because `sandbox-runtime`
  leaves placeholders it did not create in place. Sessions created before
  this keep working in the workspace folder. The host's own git commands run
  with hooks and fsmonitor off, so nothing from the repository runs outside
  the sandbox.
- **Host-controlled agent configuration**, as found necessary:
  - Codex: a per-session wrapper (`CODEX_PATH`) plus `CODEX_CONFIG` turn off
    every MCP server in your `~/.codex/config.toml` and the workspace's
    `.codex/config.toml` by name (Codex merges overrides; only names are read),
    and the `hooks`, `plugins`, `remote_plugin`, `apps`, browser and
    computer-use features. ACP mode `agent-full-access`.
  - Claude Code: SDK options `settingSources: []`, `strictMcpConfig: true`;
    `ENABLE_CLAUDEAI_MCP_SERVERS=false`, no marketplace auto-install,
    updates or telemetry. `plugins` holds only the session's skills (below).
  - OpenCode: `~/.config/opencode` is hidden inside its sandbox and a host
    config is supplied via `XDG_CONFIG_HOME`; project config and Claude Code
    compatibility off.
  - Cursor: `~/.cursor` (your MCP servers, hooks, plugins, skills) is hidden;
    `CURSOR_CONFIG_DIR`/`CURSOR_DATA_DIR` point at `~/.local/share/agenthost-cursor`;
    the login in `~/.config/cursor` stays readable. `--sandbox disabled`,
    ACP `authenticate` with `cursor_login`.
  - Antigravity CLI (`agy acp --disable-telemetry`, its own `--sandbox` off):
    only `~/.gemini/antigravity-cli` (settings, logs, the file login) and
    `~/.gemini/antigravity` (conversations) are writable; `~/.gemini/config`
    (plugins, `mcp_config.json`, hooks, skills, rules), `~/.gemini/skills`,
    `extensions` and `commands` are hidden. `antigravity-cli/hooks.json` sits
    in a writable folder, so it can't be hidden.
- **Gateway without the proxy.** Cursor's MCP client ignores `HTTP_PROXY`, so
  Cursor and Antigravity get the gateway at the proxy's own address
  (`http://127.0.0.1:3128/s/<token>/mcp` on Linux, which the sandbox runtime
  bridges to the session proxy and excludes via `NO_PROXY`); the proxy sends
  origin-form `/s/…` requests to the gateway.
- **Streaming.** Chunks go to clients as ephemeral `session.delta`
  notifications; the coalesced text is stored as one `agent.message` when the
  text ends (before a tool call, or at turn end).
- **Secrets.** Secret Service (via `secret-tool`, secrets on stdin) if one
  answers, else owner-only files under `data/secrets`; macOS Keychain. The
  choice is recorded on first start. This settles the spec's milestone 1 open
  question.
- **Relay identity.** A host's relay id is derived from its Ed25519 relay key,
  so ids cannot be claimed. The relay pairing token is derived from the QR
  secret, so the relay never learns the Noise PSK.
- **Extra protocol methods** beyond the spec's table: `host.check`,
  `approval.list`, `connector.sign_in`, `connector.refresh`,
  `device.pair_confirm`, `device.rename`, `events.unsubscribe`;
  `session.list {watch:true}` gives the snapshot-then-changes stream.
- **Repeated failure guard.** The same failing tool call three times in one
  turn cancels the turn; an agent that ignores cancel for 3 s is restarted
  and resumed.

- **A session's changes and files, read only** (25 Nov 2026, protocol 11).
  `session.changes` is `git diff` from where the session's branch left the
  remote's main branch (`merge-base` with `origin/HEAD`, else `origin/main`
  or `origin/master`), in its worktree, so uncommitted work counts. The host
  fetches that branch first (at most once a minute per repository, 15 s at
  most; offline, what was fetched last stands), so a local `main` that is
  behind doesn't matter; a repository without a remote compares with the
  branch the workspace has checked out. Each untracked file
  is added to the patch as an added one; an archived session
  whose worktree is gone gets its branch's commits. `session.files` is what
  git tracks plus what it doesn't ignore (every file for a folder outside
  git), `session.file_read` one file's first megabyte. Git runs as it does
  for worktrees (no hooks) with external diff and textconv off; a path or a
  link that leaves the session's folder is refused. All three need only the
  sessions capability, so paired devices can use them: the agent can already
  print any of this in the conversation. The desktop draws them with
  rune-kit's diff view, tree and highlighter. Tested on Linux in process
  (`tests/files_core.rs` against a real repository; the desktop's model and
  both tabs laid out and clicked through headless in both looks). Not yet
  seen as pixels, not run on macOS, and not joined end to end to a live host
  session. Not built: review comments on diff lines, images, search inside a
  file, the iOS app.

- **Terminals are the host's, and local only** (25 Nov 2026, protocol 10).
  The desktop's terminal is a shell `agenthostd` runs in a pseudo-terminal it
  owns; the app is only the emulator (`alacritty_terminal` drawn with Rune's
  `grid`). The host keeps the last megabyte of output to replay, and stops
  reading the shell while an attached client is 512 KB behind its last
  acknowledgement (a client quiet for 2 s no longer holds it up). Every
  `terminal.*` method is admin only, so paired devices get none; letting a
  phone in would need a policy like screen sharing's. Tested on Linux in
  process: the host's API against a real `sh` (`tests/terminal_core.rs`:
  run, resize, replay after reconnecting, a 3 MB flood, refusal for a phone),
  the app's emulator and keys, the panel laid out and typed into headless in
  both looks, and the app's model joined to a real host and shell. Not yet
  seen as pixels or typed into by hand, and not run on macOS. Known gaps: no
  mouse reporting to programs, no input methods (IME), box-drawing characters
  drawn from the font (rows may show seams), and no inline images.

- **A browser per workspace, for agents and you** (25 Nov 2026, protocol 12).
  `agenthostd` runs a headless Chromium (the one installed, or
  `$AGENTHOST_BROWSER`) per workspace, with its own profile in
  `<data>/browser/<workspace>`, so a sign-in lasts and every session of that
  workspace finds it. The host drives it over `--remote-debugging-pipe` (no
  port), sends its traffic through an egress proxy that allows what the
  workspace's network settings allow and nothing on this computer (localhost
  included), denies downloads, only opens http(s), and stops it after 10
  minutes unused (the profile stays; quitting saves the cookies). Agents get
  `agenthost__browser_*` tools (navigate, an accessibility snapshot with refs,
  click, type, keys, select, screenshot, console, evaluate, wait, tabs), one
  tab per session plus its popups; a session asks the user once ("Use the
  browser" in Settings can make it not ask). The desktop's Browser tab (⇧⌘B /
  Ctrl+Shift+B) shows the workspace's tabs as JPEG frames decoded off the UI
  thread into a Rune `NativeSurface` (at most two frames ahead of the app's
  acknowledgement, newer ones replacing older), and sends clicks, wheel, keys
  and paste back. A site the workspace's network rules don't include is asked
  about in the tab, under the address bar (27 Nov 2026): Allow adds it to the
  workspace's extra hosts (its agents' too) and reloads the page, Don't Allow
  keeps it refused and quiet until Ask Again; with the tab out of sight a
  toast says so. The host lists only refusals a rule could lift (not this
  computer or the local network), and extra hosts may be wildcards
  (`*.example.com`: every subdomain, not the name itself). Every `browser.*`
  method is admin only. Tested: protocol and
  host units here (URL rules, snapshot outline, keys, frame flow control),
  the panel laid out and clicked/typed headless in both looks, and the app
  joined to a real in-process host (start failure shown in the panel, phone
  refused). `tests/browser_core.rs` drives a real Chromium (an agent fills a
  form, the panel gets frames and typing, localhost refused, sign-ins outlive
  a restart and clearing forgets them, example.com through the proxy) but only
  runs with `AGENTHOST_TEST_BROWSER=1` outside an agent sandbox (Chromium
  can't start inside one); it passes against Chromium 158 on Linux. Not seen as pixels,
  not run on macOS. Not built: reaching a dev server in a session's sandbox
  (it has its own network namespace), iOS, file uploads, cursor shapes, IME.

- **The browser tab, closer to a browser** (3 Dec 2026, no protocol bump:
  `BrowserOpenParams.scale` and `BrowserTab.opener_id` are optional). Sharpness:
  only the first tab opened used to be drawn at the display's pixels (the size
  was asked for only when the view was laid out); now every tab on show is
  fitted on each poll (`browser_refit`), a new tab opens at the display's scale,
  a page's popup takes its opener's size and scale, an agent's tab keeps its
  size but is drawn as sharp as it is shown (the agent's screenshots stay 1×),
  and your own tab's picture is drawn pixel for pixel instead of fitted
  (`browser_placed`). Pictures are PNG while the page is still or changes now
  and then, JPEG after three frames in quick succession, PNG again 300 ms after
  the last (`calm`); recordings stay JPEG. Tabs: rune-kit's `TabStrip` (shared
  shrinking widths, spinner while loading, drag to reorder, middle click
  closes), a closed tab leaves at once and its right neighbour comes forward, a
  page's new tab opens beside it and comes to the front, and ⌘/Ctrl+T, W,
  Shift+T, 1–9 and Ctrl+Tab work from the page and the address field. Headless
  desktop tests cover all of that on a 1.5× display. Also: each tab's site icon
  (`BrowserTab.favicon`, a 32 px PNG the page's own browser draws), the pointer
  the page wants under yours (`BrowserTab.cursor`: a hand over links, an I-beam
  over text), a menu for `<select>` boxes drawn in the page (a browser without
  a window draws none), all three from one script the host adds to every page
  in a world of its own (`browser/page.js`); a page's alert, confirm or prompt
  waits in a bar for your answer in a tab of yours that you watch
  (`BrowserTab.dialog`, `browser.navigate` with `accept_dialog` /
  `dismiss_dialog`; an agent's is still answered yes at once; a prompt is
  answered with its default text); and the address field is a pill with a lock,
  a "not secure" mark or a file mark. **Not run: real Chromium**
  (`pictures_are_as_sharp_as_the_display_and_exact_when_the_page_is_still` and
  `a_page_has_its_icon_its_pointer_a_select_menu_and_dialogs_that_wait` in
  `tests/browser_core.rs`, with `AGENTHOST_TEST_BROWSER=1`), **and nothing seen
  on screen.** Not built: downloads (still refused, on purpose: where they go
  and whether agents may start them needs deciding), typing a prompt's answer,
  the pointer and select menu inside cross-site frames.
- **Files from agents, and recordings of the browser** (26 Nov 2026,
  protocol 13). `agenthost__send_file` sends the user a file from the
  session's folder, its temp folder or a quick task's scratch folder
  (resolved through links; anything else is refused), up to 25 MB, without
  asking. `agenthost__browser_record_start` / `_stop` record the session's
  browser tab: the tab's screencast runs while recording (watched or not),
  a thread decodes the JPEG frames, encodes H.264 with OpenH264 (built from
  source; screen-content mode, at most 10 pictures a second, ~0.9 Mbps, a key
  frame every 5 s) and `crate::mp4` writes the MP4 (index first, variable
  frame rate). At most 3 minutes; it follows the agent to another tab, and is
  thrown away if the session ends first. "Record the browser" in Settings
  defaults to not asking and can be set to ask. Both become an `agent.file`
  event (`AgentFile`: the attachment, kind, caption, a JPEG poster, length,
  size) kept with the session's attachments and read with `attachment.read`,
  so paired devices get them too (they still can't open the live browser).
  Desktop: inline images, a poster with a play glyph for videos, chips for
  the rest; a click saves to `~/Downloads/AgentOS` and opens it with the
  system's opener (only documents and media open by themselves). iOS: inline
  images, AVKit `VideoPlayer` for recordings, QuickLook for files, ShareLink.
  Tested here: the muxer, the encoder end to end (ffprobe reads the MP4 as
  H.264 with the expected frames and length), path rules, the desktop items
  headless in both looks and their download loop. On the host (26 Nov):
  `tests/agent_files.rs` (send_file through the gateway with the fake agent:
  sent, read back, refused outside its folders and through a link) and a
  real-Chromium recording in `tests/browser_core.rs` (1280×800 H.264 that
  ffprobe reads, a viewer coming and going) pass. iOS **never compiled**;
  no pixels seen on desktop or iOS; not played on a real iPhone.

- **No phone notifications while you are at the desktop app** (28 Nov 2026,
  protocol 14). The desktop app tells the host (`client.presence`) while its
  window is in front and has had input in the last three minutes, again
  every minute; the host sends phones nothing meanwhile (test notifications
  excepted). The host stops believing it when the connection closes or after
  150 seconds of silence. Always on, no setting. Tested in process (host and
  desktop); the end-to-end test through the APNs stand-in runs only in CI,
  and it has not been tried with a real desktop and iPhone.

- **Skills, approved one by one** (1 Dec 2026, protocol 16). Skills you
  installed (`~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`) reach
  a session only after `skill.approve`, as the copy taken then, in the
  workspaces that have them on (`Workspace::skills`) or everywhere; a
  project's own (`.claude/skills`, `.agents/skills`) come with it unless the
  workspace turns them off. Claude Code gets host-built plugins
  (`<session temp>.cfg/plugins/{skills,project}`) through the SDK's `plugins`
  option; Codex gets `skills.config` overrides that turn off, by `SKILL.md`
  path, what is not on; `~/.agents/skills` is hidden from sandboxes. Desktop:
  Settings → Skills and a Skills group per workspace; CLI: `agenthost skill`.
  The Codex block of a session's start now runs after its worktree exists,
  so a new session's overrides see the project's `.codex/config.toml` too.
  Tested in process (`tests/skills_core.rs`, the desktop's
  `skills_settings_lay_out_and_say_what_they_do`). Checked by hand against
  the pinned agents, outside a session: Claude Code (SDK 0.3.323) lists the
  host-built plugins' skills with settings off, and Codex 0.166.0's
  `skills/list` shows exactly the unapproved ones off with the host's `-c`
  override. **Not run**: a real Claude Code or Codex session on a host with
  this change (so the path through `claude-agent-acp` and `codex-acp`'s
  per-thread config is unverified), the sandbox hiding `~/.agents/skills`,
  macOS, and the desktop pages on a screen. No iOS screens: approving is for
  the host's own computer. OpenCode, Cursor and Antigravity get no skills.

## Known issues

- `agenthost-cli::remote::connect` reports why a tunnel closed only as text; the FFI parses the code out of it.
- The iOS library pulls in the CLI's dependencies (clap, qrcode); splitting `Client`/`remote` into a lib-only crate would slim it.
- Unpair on the phone is local only (a phone may not call `device.revoke`); revoke it on the desktop too.

- Codex turns hung twice (no output from Codex at all, no denied hosts). Not
  reproducible on retry. Cancel or end recovers.
- `codex-acp` 2.6.0 bundles Codex 0.166.0, not the 0.169.0 the spike tested.
  Setting `CODEX_PATH` to another binary is possible but not wired.
- OpenCode is found on `PATH`; the first `opencode` here was 1.2.22, so the
  host picks the first 2.x it finds (override with `AGENTHOST_OPENCODE_BIN`).
- Codex can still read its own stored MCP OAuth tokens in `~/.codex` (its own
  state path); the proxy blocks their hosts.
- On macOS, Claude Code's login check is a guess (`~/.claude.json` exists).
- Cursor's blocking extension requests (`cursor/ask_question`,
  `cursor/create_plan`) are answered "method not found"; they could be passed
  to the desktop and phone instead.
- Antigravity CLI: its login is in the keyring, which no session can reach
  (D-Bus is a Unix socket), or else in a file in `~/.gemini/antigravity-cli`
  whose name it doesn't document. "Logged in" therefore means that folder
  exists, and the Linux fix signs in with D-Bus out of reach
  (`DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent agy acp --login`, which
  asks for the code from the browser) so the login goes to the file; **not
  checked end to end**. A session the agent refuses for want of a login now
  fails with that fix. No profiles yet, and no API key login. Its hosts are
  read from the binary (Cloud Code, AI Code, Gemini API, Vertex, OAuth,
  `antigravity.google`) until a real turn runs. Sessions and profiles stored
  as `gemini` (Gemini CLI, which it replaced) load as Antigravity.
- Voice: on the desktop the words appear while you talk (about a second
  behind); the model is multilingual and detects the language itself.
  Recordings up to 10 minutes. The model loads on first use (about 1.5 s,
  roughly 1 GB of memory while loaded) and stays loaded.
- Attachments are copied into the session's attachments folder (beside its
  temp folder, read-only inside the sandbox), so the agent can
  read them but they are not in the workspace; they are deleted with the
  session's temp folder when it ends.
- Not checked: each provider's terms for third-party ACP clients on
  subscription logins (the spec lists this before milestone 2).
