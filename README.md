# rustling-tulip

rustling-tulip is a desktop app for Windows and Apple silicon Macs for running many Claude Code sessions side by side, across your repos and multi-repo workspaces. A background daemon owns every terminal, so sessions keep running when you close the window and come back after a reboot. Each session can get its own git worktree and branch, and the sidebar shows which sessions are working, which have finished and which need you. It runs the `claude` CLI you already have; it never calls the Anthropic API itself.

It is alpha software.

![The main window: sessions grouped by repo in the sidebar, two session panes in a tab, and the status footer](docs/images/sessions.png)

## Features

### Sessions and the sidebar

- Start a Claude session or a plain shell in a repo's own folder, or in a new git worktree on its own branch, so parallel sessions never edit the same checkout.
- Add any folder as a repo: one that is not a git repo shows as DIR and opens sessions in place, with no worktree or branch choice.
- Group repos into a workspace: one session works across all of them, with their relative paths kept. A VS Code `.code-workspace` file next to a repo is offered as a workspace.
- Every session's status has its own shape and colour: working, asking you something, finished while you were away, idle, or idle with background work still running.
- Tab pills and, on Windows, a badge on the taskbar button count the sessions that need you, and show nothing at zero; Settings can show busy or idle counts instead. A blue count on the taskbar, the tabs and the Sessions icon shows sessions that finished while you weren't looking; looking at one clears it. On macOS, the Dock icon shows how many sessions need you, or how many finished unseen while none do.
- The Needs You panel lists every session waiting on you, longest wait first, with what each asks: its question, the tool it wants to run, or the plan to approve. A notification fires when a session needs you or finishes (skipped when you are already looking at it), after a wait you choose for Finished.
- Notifications can be the app's own toasts, which answer a prompt or go to its pane without taking focus, at any of eight spots around the screen's edge; on macOS they always are. They show over a full-screen app or game too, held back only by Do Not Disturb and presentation mode. Each kind plays its own sound: a chime from the bundled list, your own .wav or .ogg, or none.
- Turn on session summaries in Settings › Dashboard and each finished turn of a Claude session gets a one-line summary, kept across restarts, with a daily cap on what they spend.
- The Dashboard tab, opened from the activity rail, opens on By repo: a lane per repo with its sessions, their agents and two hours of activity, and a click on a session opens its drawer. Compact shows every running agent by repo, with its state, work and subagents (each with its model and effort level) and no scrolling, and the Dashboard remembers the view you chose.
- Its By status view adds context, recent work, cost, a two-hour activity bar and each session's Linear issue with its state and title. A session's drawer lists its subagents, shells and gates, its worktree, tokens and start time, and a button to open its issue.
- Dashboard rows list the gate runs a session holds or queues for, its two-hour track marks when they held a slot, and a dispatch run's row has its own activity bar.
- Answer a session's question or permission prompt from the Dashboard with one click, or jump to its pane; the header counts today's cost, tokens, commits and issues Done across every session, and each open Linear release's progress.
- Click the Dashboard header's Today figure to open a Costs tab: your subscriptions' share and DeepSeek spend split by repo, day and session, for this PC or all hosts.
- A session's dispatch runs (DS) and subagents (SA) nest under it in the sidebar, a run's own subagents under the run, and a chevron folds them away; a button beside the Sessions title folds or opens them all at once. Settings chooses whether finished subagents stay, how many and for how long, and whether all rows, only finished ones or none draw compact. Click one, or drag it onto a pane, to follow its transcript as chat rows, like a session's chat; the pane header's Chat | Log switch shows it as a log instead, and each pane remembers its choice. A run's pane adds its cost, tokens and a Stop button, and the Dashboard lists each run under the session that started it.
- A transcript's Log draws replies, tool calls and their output in the terminal's font and size, colours each call by how it ended, shortens its working folder and folds long output behind +N lines, which a click expands; drag or double- or triple-click to select and Ctrl+C to copy, and Ctrl+click a path or URL to open it, or Ctrl+Shift+click for the link menu.
- `rustling-tulipd` drives sessions from a shell or a script: `sessions`, `read`, `spawn`, `send`, `kill`, `wait` and `watch`, each with `--json`.
- Ctrl+Shift+P opens a jump palette: type to find any open pane, tab, session, repo or workspace, and Enter goes straight there. It also opens a shell on any connected computer.
- Open a repo's, workspace's or tab's menu from the keyboard with Shift+F10 or the Menu key.
- Tabs and split panes: drag a pane or a sidebar session onto a pane to split, swap or move it, rearrange a tab into a grid, and undo a closed tab or a moved pane. Closing a tab with running sessions asks whether to keep them running or stop them.
- A tab you haven't named is named after the repos and workspaces of its sessions.
- The sidebar groups sessions by repo or by tab, in Comfortable or Compact rows, with session names smaller than the repo name that holds them, and can show every session under a repo, only the busy ones, or just a count. Repo, workspace and tab headers carry a colour stripe, a different one for each repo until you pick your own, a session's subagent and run rows take its colour, and the shown tab's top line splits into its sessions' colours.
- Repos sort with the ones that need you on top, by latest activity, or in your own order, and an All / Active switch hides the repos and workspaces with nothing running.
- Right-click a repo or workspace for a Spawn submenu: Last, each agent, Shell and your presets. The New session dialog picks its target from a list that narrows as you type, Claude's model (Fable included) and its effort level from Low to Max, and in Advanced takes your own command-line arguments, which Duplicate and Launch last repeat.
- Pick each host's default shell for new sessions and shells, from the shells installed there (PowerShell, cmd, Git Bash, WSL, Nushell, fish, zsh or bash) or your own command. Claude sessions start inside it.
- Launch again with one click: a repo's last launch settings are replayed from its row. Presets start many sessions at once from a prompts file, a folder or GitHub issue ranges, and on a remote host the wizard takes typed paths on that host.
- In the terminal, copying from Claude Code's boxed panels leaves out the borders, URLs open with Ctrl+click, Ctrl+click on a file path or a `file://` link opens it in its default app (at the line a `:42` or `#L42` names, or from a pick menu when it is in several of the session's worktrees; inside a selected path it opens exactly the selected text), a Markdown link shown raw, such as `[plan](docs/plan.md)`, opens the file it names, Ctrl+Shift+click or Ctrl+right-click offers the viewer, its folder or Follow in tab, a tab that tails the file live on any host, shell commands get a pass/fail mark in the gutter with copy and re-run, and two header buttons jump between the prompts you sent.
- Terminal programs that ask for urxvt or pixel-precise mouse reporting get clicks, drags and the wheel in the format they asked for.
- Linear issue identifiers such as RT-12 and linear.app issue links are underlined in the terminal: resting on one shows the issue's card, and Ctrl+click opens it in the Linear app or your browser. A session title naming an issue shows it as a chip in its state colour, on the Dashboard and on subagent and run rows too. Settings › Linear saves the Linear API key on each host (or reads `LINEAR_API_KEY`), turns the links off, and tests the key.
- The Plan tab, next to the Dashboard, shows your repos' Linear issues in columns by to do, doing, blocked and done, with the live sessions working on each. Open an issue to read it, jump to its session, start a session on it in a new worktree, or answer a blocked one from a session. It uses the same Linear key as the issue links, set in Settings › Linear.
- When Claude exits, its pane stays a working shell, and its Chat and Summary views turn off until Claude starts again.
- Start Claude yourself in a plain shell, by name, an alias or a wrapper, and the pane gets Chat and Summary while it runs. Settings › Claude can install the app's hooks in Claude Code's own settings, so such a Claude reports its conversation and status too.
- On macOS hosts, programs that ask the terminal for its colours, such as bat and delta, get your theme's.
- Secret environment values you give a session are stored in Windows Credential Manager, or a Mac's login Keychain, never in a settings file.

![The Dashboard tab's By repo view: a queue and cards for the sessions waiting on you, the accounts card saying when they run dry, then a lane per repo with each session's two-hour activity bar, its next To do issues with Open plan, and its sessions, subagents and background work](docs/images/dashboard.png)

![The Plan tab: each repo's Linear issues in To do, Doing, Blocked and Done columns, with the sessions working on an issue under its card](docs/images/plan.png)

![The Costs tab: today's, the week's, the month's and all spend, a 30-day daily chart, and the split by repository, day and session](docs/images/costs.png)

### Chat and summary views

- A Claude session's pane can show its conversation as a chat instead of the terminal (the pane's Chat button, its menu or Ctrl+Shift+M), with answers appearing as they are written. Each session remembers which view it was last shown in.
- Answer Claude's questions, plans and permission prompts from cards, by click or key or in your own words in the card's text box, and send messages from a box under the chat that keeps your text when a send is refused.
- Rewind, /btw side questions, the transcript screen and questions whose options carry previews show as cards too: pick a point to rewind to, read a /btw answer, or close a screen from the chat.
- A tool result cut at 8 KB offers Show all, and a message from another agent session or a subagent shows as its own bubble naming the sender.
- The message box lists the session's commands and skills as you type /, marking those that open in the terminal, and its files to mention as you type @. Paste an image, drop files on the chat or pick them with Attach, and their paths join your message.
- Under the message box, the session's model and effort, such as Opus 5.5 · high, open a model picker in the chat that switches this session's model or steps its effort, and Quick replies such as "continue" or "yes" send in one click.
- Messages you queue while Claude works, slash and shell commands and ones typed in the terminal included, show in the chat in order until Claude picks them up.
- A strip under the chat shows what is still running: subagents, background shells and the next wakeup, with their ages.
- A Bash or PowerShell card shows its command one statement per line, and a command that writes a log offers Tail: a scrolling box under the card that follows the file as it grows, wherever the file is. A file path in an answer or a question card is a link in its own colour that opens the file, and Ctrl+Shift+click on it offers the same menu as the terminal's.
- Pull a draft left in the terminal's prompt box into the message box to edit, send it as it stands or clear it once you confirm, and send or edit Claude's suggested next prompt with one click.
- Each Code Mode script shows as soon as it starts, under what Claude said before it, as one line with its description, time and the calls it ran, and a failed script's error under it.
- The Summary view (Ctrl+Shift+U) shows a session as one line per stretch of work, each opening into its messages.
- The pane header shows how much of the session's context is used, coloured as the Dashboard colours it, or the tokens used when the model's limit isn't known.
- Long replies written as expandable text open a short phrase into its longer form with a click, one level at a time.
- Compact mode, on by default, folds a run of reads, searches and commands into one line you can open. The chat column keeps a readable width on wide panes, and each turn's final answer sits in its own box.

![A Claude session's pane in the chat view, with its conversation, a permission card and the message box](docs/images/chat.png)

### Claude accounts

- Save several Claude logins and switch between them. The footer shows the account in use with its five-hour and weekly usage, and the account list adds its Fable weekly limit while Fable is in use; click it to switch, turn auto-switch on and see when your accounts run dry.
- The Dashboard's need-you band shows when your accounts run dry and for how long, and every need-you count adds one while all accounts are blocked.
- Settings › Accounts lists your saved accounts to switch, rename, reorder, remove (after you confirm) or add, logs in a new account or signs one in again, sets auto-switch's threshold, cooldown, strategy and forecast window, and can let new sessions continue on another account without asking.
- Each account shows its extra-usage spend and prepaid credit balance, and Settings › Accounts can let an account spend its prepaid credits once every account's usage is used up.
- Each account signs in through a browser profile of its own, so signing in again finds the browser already signed in to it. An account's row says a week ahead when its sign-in is about to end.
- A toast tells you when auto-switch changes accounts, finds every account used up, or stops.

![The footer's account popover: each saved account's five-hour and weekly usage with its resets, a Switch button, the account in use, and auto-switch at 85%](docs/images/accounts.png)

### Gates

- On Windows, a Gates view on the activity rail shows this PC's gate slots, the runs holding them, waiting gates and the queue, and sets each pool's slot count. Each row shows its command's usual time beside its own, and its tooltip gives the run's reason and how long it usually takes.
- Every remote builder has a block under its own name. While one is reserved for a measurement, the block says by whom and lists your runs waiting behind it.
- A queued run names the builders it waits for, and a finished one says why it ran on this PC instead.
- Click a running gate to open its log in a tab that follows it as it grows and shows whether the run passed or failed.
- It lists the last two hours' gated runs with how each ended, and the last seven days' most frequent passed commands. A footer pill counts busy slots and names a run that failed in the last ten minutes.

![The Gates view: the heavy, light and builder pools with their running commands and usual times, a held slot, the queue and recent runs, and the footer's Gates pill naming a failed run](docs/images/gates.png)

### Several hosts in one window

- The app connects to this PC and every saved host you switch on, over Tailscale or SSH, and keeps each host's sessions, alerts and panels.
- The sidebar groups sessions by host, each with its own + Shell; remote panes and tabs carry their host's name, one tab can mix panes from several hosts, and an offline host dims until it reconnects.
- Spawning, shells, Add repo, presets and Settings work on any connected host: the spawn picker groups repos by host, and Settings has a host selector.
- Connections and Settings show the release each host runs and mark an older one Behind. Update it from Connections, over Tailscale or SSH, and a notice follows it until it is back; a release that ends sessions or breaks the connection is named before you confirm.
- Unbind every session of one host from Connections, the jump palette or its header: they keep running there. Rebind them into new tabs by grid, side by side, stacked, or following that host's own layout, or bind only the sessions that have no pane yet and leave your tabs as they are.
- The status bar shows CPU and RAM for This PC and any hosts you pick by right-clicking its pills, and a busy machine turns amber.
- From This PC's row in Connections, or from a device paired over the tailnet, tell every connected client to update: each counts down 10 seconds, naming the device that asked, with Cancel, and phones update on their own. When another device updates this PC, the app counts down the same way and reopens after the update.

![This PC's group in the sidebar with its + Repo and + Shell, a remote session's pane marked with its host "box" beside a local one, and the footer counting 2/3 hosts online](docs/images/multi-host.png)

### Remote access over Tailscale

- Turn on remote access in Settings and your other PCs on your tailnet can open this PC's sessions. The daemon serves only your tailnet, over TLS with a Tailscale certificate, and Settings › Remote access tells you when Tailscale is slow to answer while it keeps serving.
- The host picker lists your tailnet machines and the hosts you saved, and the app connects to every saved host you have switched on when it starts.
- A new device has to be approved on the host PC with a one-time pairing code. The Devices list shows who is connected and when each device was last seen, and Block cuts a device off until you forget it.
- Ctrl+click a file path in a remote session's terminal, or use Fetch file…, to copy the file to this PC and open it: any file the host can read, not only those in the session's folders, on a host running this release or later. An HTML page brings its images and stylesheets with it.
- Ctrl+click a folder path to fetch the whole folder, with progress and Cancel, leaving out `.git`, `node_modules` and caches. A fetched file's notice offers Fetch whole folder, and a fetched folder's offers Reveal. The link menu's Sync containing folder and open file fetches a file's whole folder and opens the file from it.
- When a host's session count changed since your last visit, the app offers to keep your layout, open all its sessions or start empty.
- Paste an image with Ctrl+V, or drop files onto a terminal, in a session on another computer: they are copied there and their paths pasted.
- The native iPhone app, over the tailnet, opens the same sessions: each as a chat or a live terminal, a Needs you tray you can answer from, a New session page, and push notifications that wait while you are at your computer; see [the phone app guide](docs/phone-app.md).

### Remote access over SSH

- Without Tailscale, connect to another Windows PC over SSH: + Add host in the Connections picker, switched to SSH, takes an alias or user@host, and Test connection checks it first. SSH hosts are Windows PCs for now.
- The installer puts its folder on your user PATH (and uninstall takes it off), so `rustling-tulipd` runs by name from a terminal or an SSH login.

![The Connections picker with a saved tailnet host and the Add host form set to SSH after a passing Test connection](docs/images/connections-ssh.png)

### Source control and diffs

- Each worktree's changes, staging, commit, discard, stashes, history and commit details, with a link to the commit on your forge.
- A plain shell that changes folder into another registered repo takes Source Control and its pane's repo chip with it.
- Side-by-side diffs with word-level changes, syntax colours, an overview ruler, F7 / Shift+F7 to step through changes, and a wrap checkbox that breaks long lines onto more rows in every open diff.
- Deleting a worktree deletes its branch only when its commits have already landed; otherwise it asks, branch by branch.

![The source control panel beside the session panes: staged and unstaged changes by folder, stashes and history](docs/images/source-control.png)

![A side-by-side diff of a Rust file with word-level changes, the wrap checkbox in its header and the overview ruler](docs/images/diff.png)

### Text and Markdown viewer

- Ctrl+Shift+click a file path in the terminal and pick Open in viewer, and it opens in a read-only viewer tab with line numbers and syntax colours, scrolled to the line the path names. A bare file name after a full path on the same line opens from that path's folder.
- Markdown files open rendered (headings, lists, task boxes, tables, code blocks), with a Rendered / Source toggle. Links open, and `#heading` links scroll to the heading, in the same file or another one (`notes.md#setup`).
- Ctrl+F finds text, a click or drag selects whole lines to copy, and a tab re-reads its file when you come back to it and the file has changed.

![A rendered Markdown file in a viewer tab, with the Rendered / Source toggle and its header buttons](docs/images/markdown-viewer.png)

### Windows and pop-outs

- Pop a pane, a whole tab (a grid, a diff, or a followed file or gate log) or a session out into its own window, for a second monitor or a diff beside your work.
- A popped pane or tab leaves a card in the main window with Focus window and Dock back. Dock back returns it to the main window.
- Pop-out windows reopen where you left them the next time the app starts.

### Recovery after a reboot

- Sessions run under a small supervisor process each, so closing the window or restarting the daemon never kills them.
- After a reboot or a crash, Claude sessions resume on their own at the next start (`claude --resume`) in their old panes, with their names and colours, and a notice says how many came back.
- Anything that could not resume waits in Recover sessions, which lists the last 7 days of ended sessions with the lost ones ticked.

### Settings

- A page per agent: Claude's permission mode, its provider (Anthropic, or DeepSeek with your own `DEEPSEEK_API_KEY`), its default effort level, and its launch command, so you can run another program, an alias or extra arguments.
- Which notifications to show and when to skip them, and whether to keep the PC awake (off, while a session is busy, or always).
- Whether the first click on a pane that isn't focused also acts in it (the default) or only focuses it.
- Start the daemon at login, the folder worktrees go in, and Manage worktrees to clean up old ones.
- Appearance: themes for the whole window and its terminals (built-in ones, Nord by default, or your own), session accent colours, terminal and interface fonts (Inter, Geist, Schibsted Grotesk or any installed font), the interface's text size and weight, the terminal's weight and frame width per app, repo, workspace or session, font sizes per session or per tab, and the window title.
- The Themes window previews every theme with its contrast check, edits any colour of your own copy, and exports or imports theme files.
- A search box finds any setting on any page (Ctrl+F), and changes wait for OK or Apply; Cancel or Esc discards them. Appearance and the Themes picker preview a change at once.
- The Chat section sets Compact or Comfortable and the chat's maximum width, and Diagnostics has a Detailed logging switch and Open logs folder.
- Update notices have a What's new button with the release notes for every version since the one you had, and a right-click on the version in the status bar checks for updates at once.

![The Settings window on its General page](docs/images/settings.png)

![The Themes window: the theme list with a live preview and its contrast check](docs/images/themes.png)

## Install

On Windows:

1. Install [Claude Code](https://github.com/anthropics/claude-code) and check that `claude` runs from a terminal: rustling-tulip finds it on your `PATH`.
2. Download `rustling-tulip-<version>-setup.exe` from the [latest release](https://github.com/leftos/rustling-tulip/releases/latest) and run it. It installs for your user only, with no administrator prompt, and can start the daemon when you log in.
3. The installer and the app are signed with a verified publisher, so Windows names who made them. While the signature is new, SmartScreen may still warn on first run: choose More info, then Run anyway.

On a Mac with Apple silicon (there is no build for Intel Macs):

1. Install [Claude Code](https://github.com/anthropics/claude-code) and check that `claude` runs from a terminal.
2. Download `rustling-tulip-<version>-macos-arm64.dmg` from the [latest release](https://github.com/leftos/rustling-tulip/releases/latest), open it and drag rustling-tulip into Applications. The app is signed and notarized, so it opens without a warning.
3. Run it from Applications: a copy run from the disk image or from Downloads cannot update itself.

Remote access over Tailscale needs [Tailscale](https://tailscale.com/) on both PCs, signed in to the same tailnet, with HTTPS certificates turned on for it. Remote access over SSH needs only an SSH login to the other PC.

## What's changed

Each release's changes are in [CHANGELOG.md](CHANGELOG.md) and on the [releases page](https://github.com/leftos/rustling-tulip/releases).

## Building from source

See [docs/README.md](docs/README.md) for the layout, build commands and developer docs.

## License

MIT.
