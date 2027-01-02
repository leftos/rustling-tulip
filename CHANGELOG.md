# Changelog

What changed in each release of rustling-tulip, newest first. Installers are on the [releases page](https://github.com/leftos/rustling-tulip/releases).

## Unreleased

### Added

- A gate's log opens with its stages and failures listed beside the whole output, and a failed run opens at its first failure.
- Find text anywhere in a gate's log with Ctrl+F or its Find button, and step through the matches.
- File paths and web addresses in a gate's log are links, and a line wider than the tab scrolls sideways with Shift and the wheel.
- While Claude compacts a conversation, Chat shows "Compacting…" with the time so far, on the desktop and the phone.
- The Gates view shows the gates of every connected computer, and a click on a busy run there opens its live log.
- Chat shows what Claude says it is doing, such as "Commit the snapshot and push both repos", over the message box on the desktop and the phone.
- /compact shows in Chat as soon as you send or type it, and stays while Claude compacts the conversation.
- Ctrl+click a log file on another computer to follow it live in a tab, instead of opening a copy that never grows.
- Focus follows the pointer, a new setting under General: moving onto a pane focuses it, so you can type without a click. Off by default.
- Click a queued or recent run in the Gates view to open its log, as you can a busy one.
- File paths and web addresses inside an opened command or tool card in Chat are links you can click, or tap on the phone.

### Fixed

- Source control follows the folder of a standalone shell after you start Claude in it, as it does before.
- Sessions in the folders of a repo registered at a drive root, such as D:\, show under that repo.
- On the phone, the Desktop tabs order tells unnamed tabs on the same repo apart, as the desktop does.
- Stopping a background copy or a dispatch run no longer ends a program that shares a console with another running Claude session.
- Stopping a headless session also ends the commands and servers it started, which used to keep running.
- Stopping a run or a session no longer leaves behind a program it had just started, or says when it could not tell.
- The daemon no longer writes to disk about once a second for every working session.
- When Linear's rate limit is used up, the Plan tab says so instead of loading, and nothing more is asked until it resets.
- A session you stop or park from another client leaves Needs you, and one that a signal ended on a Mac stays there.
- On the phone, the Paste button's corners match its border at every text size.
- The app's own permission toast shows the command it asks about in a readable colour.
- The jump palette no longer opens over the menu of a dispatch run, the CPU and RAM pill or the version.
- In the Plan tab, Start stays where it is when an issue's details fail to load.
- Chat shows a running script's card while Claude Code's file panel is open.
- Opening a chat around a /clear no longer jumps back to the old conversation or drops its waiting messages.
- Pop-out windows that reopen when the app starts stay behind the main window instead of covering it.
- A window that was minimized stays minimized when an update restarts the app.
- The app uses a small part of one processor core while sessions work, instead of a whole one.
- After a Mac wakes from sleep, the ages and countdowns in the app are right again.

## v0.23.11-alpha

### Highlights

- Chat keeps up with long scripts: what Claude says and the script's card show while it runs, and finished ones show as done.
- New sessions can continue after an account switch without Claude Code stopping to ask, a setting under Accounts.
- The Gates view names each builder and shows when one is reserved, by whom, and what waits behind it.

### Added

- New sessions can continue after an account switch without Claude Code stopping to ask, a setting under Accounts. Off by default.
- The Gates view names the remote builder, and a running gate's tooltip gives its reason and how long it usually takes.
- The Gates view shows when a builder is reserved for a measurement, by whom, and which of your runs are waiting behind it.
- The Gates view says which builders a queued run waits for, and why a finished one ran on this computer instead.

### Fixed

- Chat shows a script's card as soon as the script starts, where a long one used to appear only once it ended.
- Chat shows what Claude says before a long script while that script runs, where it used to appear only once the script ended.
- In Chat, a script that returns nothing shows as done when it ends, instead of running for good.
- The Gates view no longer names a holder of the critical slot while that slot is free.

## v0.23.10-alpha

### Fixed

- You can go back from the review of your answers to the questions and change one, on the desktop and the phone.

## v0.23.9-alpha

### Highlights

- Each Claude account signs in through a browser profile of its own, so renewing one no longer needs the right browser open.
- The app says a week ahead when a sign-in is about to end.

### Added

- Log in again opens the sign-in page in a browser profile kept for that account, so your next renewal finds it already signed in.
- Settings › Accounts and the accounts popover say when a sign-in is about to end, and offer Log in again from a week before.

### Fixed

- Ctrl+click a Markdown link in a terminal, such as `[plan](docs/plan.md)`, to open its file, even when the path starts from another folder.
- Logging in again to the account in use says the new sign-in was not saved and what to do, instead of reporting success.
- While a login you started with Log in again runs, that account's row shows Cancel login instead of a greyed button.

## v0.23.8-alpha

### Highlights

- Chat shows what you queue while Claude works, commands and messages typed in the terminal included.
- Chat shows every question, permission or plan a session waits on, even in a terminal as narrow as the phone's.
- Long lines in a diff wrap with one click.

### Added

- A wrap checkbox in a diff's header breaks long lines onto more rows instead of cutting them off, in every open diff at once.

### Fixed

- Chat shows a question's card in a narrow terminal, such as the phone's, where recent Claude Code versions shorten key hints or wrap tabs.
- Chat shows every question, permission or plan a session waits on, like the phone's Home, with Answer in Terminal when it can't read the terminal.
- On the phone, a session with background work still running shows a blue ring and word instead of the grey an idle one has.
- Chat shows messages queued while Claude works, in order, until Claude picks them up, including commands and ones typed in the terminal.
- Chat no longer shows an answer twice, one copy stuck at "writing", after a shell command or a finished background task.
- Chat and the Dashboard show how full the context is for every Claude model, and tokens used where the limit isn't known.

## v0.23.7-alpha

### Added

- Ctrl+right-click a link for what Ctrl+Shift+click does: a file path's menu, in terminals, transcripts and chat answers.
- The link menu for another computer's file offers Sync containing folder and open file, which fetches its whole folder and opens the file from there.

### Fixed

- The chat's running-work line counts every running subagent in a narrow terminal, such as the phone's, not just some of them.
- Heads up notices show as cards in Chat again on recent Claude Code versions, which draw them indented and without the ✦.

## v0.23.6-alpha

### Fixed

- Chat shows the short replies Claude writes between steps, which it used to hide behind "Thought for 0s".
- The daemon no longer uses half a CPU core or more while programs write to a large registered repo.

## v0.23.5-alpha

### Highlights

- Scrolling on the phone follows your finger: no jump as a drag starts, no wild fling after a flick.
- Links and selections in a chat's tables line up with the text you see.
- On Windows, the app is idle while nothing on screen changes.

### Fixed

- On the phone, a flick no longer flings a list far faster than your finger moved.
- On the phone, a list no longer jumps a few pixels as you start to drag it.
- In a chat's tables, selections, underlines and link clicks line up with centred and right-aligned text.
- Pressing a link, dragging off it and letting go no longer leaves it half-pressed for your next click.
- On Windows, a link's tip and highlight in a terminal go away when the pointer leaves the window.

### Changed

- On Windows, the app draws only when something changes, not on every screen refresh.

## v0.23.4-alpha

### Added

- A `file://` link printed as plain text in a terminal opens its file on Ctrl+click, and on a click in a chat answer.

## v0.23.3-alpha

### Highlights

- Clicking a running gate opens its log in a tab that follows it as it grows and shows whether the run passed or failed.
- Stopping or parking a session also ends the commands its background copies were running.
- Repos with no colour of their own each get a different one in the sidebar, the Plan tab and the Dashboard lanes.
- A failed host update's reason reaches the device that asked, even when its connection had quietly dropped.

### Added

- Clicking a running gate in the Gates view opens its log in a tab that follows it and shows whether it passed or failed.
- A tab that follows a file or a gate's log can pop out into its own window.

### Fixed

- A session you stop or park while it waits on you no longer shows in Needs you as ended.
- The Plan detail's Start button no longer moves under your click when the issue finishes loading.
- The Plan detail shows the project of an issue the board does not list.
- Opening Start or Answer in the Plan detail now scrolls the form into view when the window is too short to show it.
- The host header's tooltips no longer paint over a menu you open from the sidebar.
- When Linear's rate limit is used up, issue links, hovers and the Plan tab wait for its reset, and Linear's status says so.
- Two unnamed tabs started on the same repo are now told apart by their session's branch or name.
- A failed host update's reason now reaches the device that asked even when its connection had quietly dropped.
- A host takes a new update request right away after a failed update.
- A device that asks for a host update while another is already running is now told it was not applied, even with the app closed.
- A host update asked for while you pair a device starts at once instead of counting down.
- After an update with no background service running, an old one started during the update is replaced by the new build's.
- An app run as administrator no longer stops the background service during an update and then leaves none running.
- The chat's running-work strip counts subagents and shells again while Claude Code's file panel is open.
- A chat on a backgrounded session's copy no longer jumps back to the original conversation's history after it has switched to the copy.
- A shell running Claude now moves under the repo or workspace added for its folder, instead of keeping its own Shell header.
- Stopping or parking a session also ends the commands its background copies were running, which Claude's own stop left behind.
- Stopping a dispatch run ends every command it started, on Windows and macOS alike.
- Checklist boxes in the Markdown viewer and the Plan detail sit level with their item's first line.
- Repos with no colour of their own now each get a different one in the sidebar, the Plan tab and the Dashboard lanes.
- On iPhone, the chat's Paste button keeps its label while the system paste control is hidden, such as behind a sheet.
- On iPhone, the system Paste buttons draw their label at the size of the buttons beside them, following the app's text size.

## v0.23.2-alpha

### Highlights

- Restart, Resume and the chat right after a Claude session is backgrounded continue its conversation instead of opening empty.
- While This PC is still connecting, a connected remote host stays usable.
- A failed host update another device asked for now tells that device why at once.
- Updates no longer leave the app on an old build or start it from a half-updated folder.

### Fixed

- A failed host update another device asked for now tells that device why at once, even when the installer stops before it begins.
- Two updates can no longer run at once from different Windows sessions on the same machine, such as a remote login's.
- When Claude exits in a shell, the session reads as the shell again at once, whatever its prompt looks like, with no brief Working flash.
- After an update, an old background service that started while it ran is replaced by the new build's.
- A failed update no longer holds things up for 30 seconds waiting for the old background service.
- Opening the app while an update is being installed no longer starts the old background service from a half-updated folder.
- Restart, Resume and the chat right after a Claude session is backgrounded continue its conversation instead of opening empty.
- While This PC is still connecting, a connected remote host stays usable: a banner at the top replaces the full-window cover.
- A host update another device asks for starts at once when only a command-line verb such as `watch` is connected, instead of counting down.
- After popping out a window's focused pane, closing a menu with Esc leaves the main window's shortcuts working without a click.
- A Dashboard key typed in Settings is no longer saved under another provider after switching providers before Apply.
## v0.23.1-alpha

### Fixed

- Copying from a panel exactly as wide as its pane, as Claude draws its replies, leaves out the panel's borders and padding again.
- Copying a list item from a panel joins its wrapped lines into one, as it does a paragraph's.

## v0.23.0-alpha

### Highlights

- A Plan tab shows your repos' Linear issues by to do, doing, blocked and done, with the sessions working on them.
- Start a session on an issue from the Plan tab, or answer a blocked one, with its branch and prompt filled in.
- Stopping or parking a Claude session also stops the copy Claude keeps working in the background.
- Paths reached through Windows 8.3 short names, as `TEMP` often reads, now match their long spelling everywhere.

### Added

- A Plan tab shows your repos' Linear issues by to do, doing, blocked and done, with their sessions and the backlog on demand.
- Clicking an issue in the Plan tab shows its description, comments and sub-issues beside the board, with a jump to its session.
- Start a session on an issue from the Plan tab, or answer a blocked one, with its branch and prompt filled in.
- The Dashboard's By repo view shows each repo's To do count and next issues, with a button that opens its plan.

### Fixed

- A session waiting on you keeps its `!` in the sidebar after the app restarts or reconnects.
- Stopping or parking a Claude session also stops its background copy, and a backgrounded session keeps its conversation for Restart, Resume and chat.
- A session's status stays right while Claude Code's file panel is open beside the conversation.
- On Windows, stopping a session ends everything it started at once, so its worktree can be removed right away.
- A chat message sent right after another is typed instead of refused, and `rustling-tulipd send` fails with the reason when a message was not typed.
- The click that brings the window forward no longer presses a chat card or Dashboard answer under it.
- A repo or worktree reached through a Windows 8.3 short path no longer lists twice, misfiles its costs or misses its existing worktree.
- An agent started by hand in a shell is followed in the folder it really runs in, so its subagents, chat and Dashboard rows appear.
- Copying from a pane narrower than a panel a session drew leaves out the panel's borders and padding, as it does when the panel fits.
- The Dashboard's two-hour track shows every gate run of its window as soon as it opens, not only the machine's latest few.
- Updating a host starts at once when only SSH or tailnet clients are attached, and names a request made over SSH "an SSH client".
- On the phone's Add a host form, Add stays above the keyboard, and a refusal goes once a field is edited.
- "Input not sent" says whether the host is reconnecting, stopped, not paired or offline.
- A host update's "Asking…" notice ends once the host is back, and a failed update stays on screen until you close it.
- Update connected clients says phones update on their own instead of saying they reload.
- The phone's session header shows when its host is reconnecting or offline, and Home tells apart hosts with similar names.
- The phone's key bar no longer cuts a key in half, Paste shows one label, and New session choices keep their place when picked.
## v0.22.0-alpha

### Highlights

- Start a session on any connected host from the phone, with the desktop's spawn fields.
- Update a host that is behind from the phone, or let a paired device tell a host's apps to update.
- Terminals, chat and the phone's Home ride out a reconnect without going blank or losing typed text.
- Typing during a reconnect now says the input was not sent, on the desktop and the phone.

### Added

- The phone app starts a session on any connected host from a New session page with the desktop's spawn fields, then opens it.
- A device paired over the tailnet can tell a host's apps to update, and each app's countdown names the device that asked.
- The phone app marks a host behind the newest release and updates it from a page listing its sessions and what the release breaks.

### Fixed

- The phone's Home keeps its rows in order through a reconnect, and a host says "Reconnecting…" instead of flashing Offline.
- A terminal keeps showing its last screen, and keeps its size, through a reconnect until its history reloads, instead of going blank.
- Chat keeps its messages, opened cards and typed text through a reconnect until the whole chat reloads, with Send paused on "Reconnecting…".
- The phone's Hosts screen says Offline, as Home does, for a host that refused this phone's key.
- Typing into a terminal whose host is reconnecting says the input was not sent, on the desktop and the phone, instead of looking sent.
- Chat reads the prompt box of a named session on a narrow terminal, such as the phone's, instead of saying it can't.
- A message sent with attached images no longer leaves a grey copy stuck under it when Claude Code joins the text to the images.

## v0.21.1-alpha

### Fixed

- Question, permission, folder-trust, rewind and side-question prompts show their cards again on Claude Code 2.1.346, which draws dialog key hints lowercase.

## v0.21.0-alpha

### Highlights

- A Costs tab splits subscription and DeepSeek spend by repo, day and session.
- The Dashboard's need-you band shows when your accounts run dry.
- Question cards answer again on Claude Code 2.1.339.
- The shown tab's top line is split into its sessions' colours.

### Added

- A Costs tab, opened from the Dashboard's Today figure, splits subscription and DeepSeek spend by repo, day and session, for this PC or all hosts.
- The Dashboard's need-you band shows when your accounts run dry, and every need-you count adds one while all accounts are blocked.

### Fixed

- Question cards answer again on Claude Code 2.1.339, whose redrawn question dialog left every answer saying "Can't read the prompt box right now."
- The Dashboard drawer's Recent work lists only a session's own commits after it merges, pulls or rebases onto main, and keeps them across a restart.
- A sidebar tab header holding many sessions keeps every colour slice visible instead of letting the gaps between them fill the stripe.
- Chat opened late keeps a turn's live replies while a Stop hook or background task keeps it going, and drops a finished turn's extra row.
- Closing a tab with Stop says its sessions closed, and undoing a tab close restores a follow pane's Log view.
- Answering a question with your own text now stops instead of sending a mix of old and new text when the field held older text.
- The Dashboard header says "1 commit" and "1 issue Done", and a narrow window keeps its need-you count and view switch visible.
- The Dashboard drawer no longer asks for a Linear key when Linear is off or still connecting.
- Dashboard rows give Now twice Summary's room, show a stuck flag's full text on hover, keep parked sessions' figures and stop flashing on open.

### Changed

- The shown tab's line along its top is split into its sessions' colours, matching the tab's stripe in the sidebar.
- The Dashboard's Issues Done now also counts the issues a session's commit messages name.

## v0.20.4-alpha

### Changed

- Sidebar repo, workspace and tab headers carry a colour stripe, subagent and run rows take their session's colour, and sessions sit slightly further in.

### Fixed

- Chat opened while a session is still working now shows the replies it has already written, instead of waiting until the turn's transcript catches up.

## v0.20.3-alpha

### Added

- Subagent and dispatch-run panes now show their transcript as chat rows, with a Chat | Log switch in the header that each pane remembers.

### Changed

- A transcript's Log view now colours each call by how it ended, shortens its working folder, and folds long output behind +N lines.

### Fixed

- Stopping a tab's sessions as you close it now closes them, instead of leaving them stopped in the sidebar's Unbound list.

## v0.20.2-alpha

### Fixed

- Typing your own answer to a question that takes several picks now ticks it and waits for Submit, instead of sticking at Sending.
- Answering a question again with your own text replaces your earlier answer instead of adding to it.

## v0.20.1-alpha

### Fixed

- Answering a question with your own text from the chat or the phone no longer leaves it stuck at Sending with a newline in the answer.

## v0.20.0-alpha

### Highlights

- The Dashboard opens on By repo, a lane per repo with its sessions, their agents and two hours of activity.
- Dashboard rows and drawers show each session's Linear issue, and the header counts the day's Done issues and each release's progress.
- Dashboard rows and activity tracks show the gate runs each session holds or waits for.
- Installing over a running app now closes and reopens it, keeping its sessions running.

### Added

- The Dashboard opens on By repo, a lane per repo with its sessions, their agents and two hours of activity; the toggle remembers your choice.
- A session's Dashboard row now lists the gate runs it holds or queues for, and a working session waiting on a gate says so.
- A dispatch run's row on the Dashboard now shows its own two-hour activity bar.
- The Dashboard's two-hour track now marks when each session's gate runs held a slot.
- Opening a session's drawer on the Dashboard now lists its subagents, shells and gates under it, whatever the session is doing.
- A Dashboard row now shows its Linear issue's state and title, finding the issue in the session's first prompt when its branch names none.
- The Dashboard header now counts the day's issues Done and shows each open Linear release's progress.
- A session's drawer on the Dashboard now shows its Linear issue, worktree, tokens and start time, with a button to open the issue.

### Fixed

- Installing over a running app no longer fails: setup now closes the app, keeping its sessions running, and opens it again afterwards.
- Two setups started at once no longer delete each other's files; the second waits for the first to finish.
- An update that fails before it installs, or meets another update already running, now brings the app back and says why it didn't install.
- A question waiting for an answer no longer stops showing as Needs you when a subagent or another session sends its agent a message.
- An update now always brings the daemon back, even if the app crashes as it restarts, and never opens a second copy of the app.
- An update that finds another copy of the app still running now stops before touching anything, instead of after stopping the daemon.
- An agent typed into a shell no longer reads as exited after /resume or /branch, and the shell keeps following it across /clear.
- A session whose only work left runs in the background no longer reports Finished when a subagent asks for permission.
- A slow update download now finishes instead of starting over at every check; only a download that receives nothing for a minute fails.
- On a remote pane, the fetch toast now names the right file when its name has spaces.
- Holding Ctrl over a selection Ctrl+click would open now underlines it and shows how to open it, as for a detected link.
- In a narrow window, the Dashboard drops columns before it cuts a session's status, and header counts that don't fit drop out whole.

## v0.19.2-alpha

### Highlights

- In Chat, a Rewind restore drops the right turns when the screen repaints late, later prompts land first, or the prompt was sent twice.
- An agent installed as a .cmd in a folder whose path holds a space, such as Program Files, starts in a workspace again.
- A Claude Code older than 2.1.152 no longer stops each new session at a Settings Warning before its first prompt.
- On the iPhone, a file shared from iCloud Drive or another Files provider arrives instead of being dropped.

### Added

- Ctrl+click inside a selection in a terminal opens the selected text as a file path, for a path the app cannot find on its own.

### Fixed

- Ctrl+click opens a terminal path whose file name holds spaces, such as `Draft 1 (levelled).mp4`, instead of stopping at the first space.
- On the iPhone, changing how long Finished alerts wait no longer shows notifications as off when the phone briefly cannot read its keys.
- On the phone, a tapped folder on a host too old to send folders, or a path whose host disconnects, now says why.
- An agent installed as a .cmd in a folder whose path holds a space, such as Program Files, starts in a workspace again.
- In Chat, a Rewind restore drops the right turns when the screen repaints late, later prompts land first, or the prompt was sent twice.
- On the phone, a share interrupted while it was being written no longer leaves a file behind in the app's storage for good.
- In Chat, a running script's live card appears when its description wraps, and keeps an issue number that ends its description.
- On the phone, a tap right after a short sideways flick of the Needs you tray reaches its card instead of being swallowed.
- On the iPhone, sharing a large file that finishes copying just past the time limit still opens the app with it.
- On the iPhone, a share that cannot be sent, such as a file over 64 MiB, no longer discards the share already waiting.
- On the iPhone, a file shared from iCloud Drive or another Files provider arrives instead of being dropped.
- On Windows, a session's past conversations, slash commands and Claude settings come from the same Claude folder its logins and folder trust use.
- The app picks Claude's account file the way Claude Code does when a `.config.json` is empty or its name's case differs.
- The Dashboard answers a question with previews whose option labels wrap, instead of refusing it as unreadable.
- The diff tab's header hides its folder when the bar is tight, instead of drawing a lone dot beside the file name.
- On the iPhone, pinching a viewer image zooms with the fingers, and dragging a zoomed image moves diagonally instead of along one axis.
- A Claude Code older than 2.1.152 no longer stops each new session at a Settings Warning before its first prompt.

### Changed

- In a narrow window the file viewer folds its Open, Reveal and Copy buttons into a ⋯ menu, so the file name shows whole.

## v0.19.1-alpha

### Highlights

- On the iPhone, share files, links and text from other apps to Rustling Tulip, which opens to send them to a session or cancel.
- On the phone, tapping a command's dot on the Terminal page opens its menu: copy the command or its output, or re-run it.
- A workspace session no longer stops at Claude's trust prompt for its repos: registering one trusts it, a linked worktree at its main repo.
- On the phone, tapping an HTML page opens it in the viewer and the share sheet, instead of doing nothing.

### Added

- On the phone, tapping a command's dot on the Terminal page opens its menu: copy the command or its output, or re-run it.
- On the iPhone, share files, links and text from other apps to Rustling Tulip, which opens to send them to a session or cancel.

### Changed

- The sidebar's Tabs view no longer repeats each session's tab name in a `T:` chip; unbound sessions keep their `unbound` chip.
- A Claude session's pane that has returned to its shell marks each command's result, with its copy and re-run menu, as a plain shell does.

### Fixed

- In Chat, a Code Mode script card's cut result offers Show all, and a script's inner shell call shows its output instead of an empty Result.
- On the phone, a host that failed to connect keeps its reason while it redials, so its card no longer jumps on every retry.
- On the phone in two panes, a Linear chip tapped on Home shows its card at once while the viewer is open.
- On a phone on its side, the Needs you card leaves Home's rows visible with the keyboard up, and the copied chip no longer covers the terminal.
- Folder trust and account switching find Claude Code's settings file where Claude Code does, including `.config.json` and a custom `USERPROFILE`.
- On the phone, a notification tap's note shows in the session pane while the list pane is collapsed.
- On the phone, a paste that arrives after its field was closed is dropped instead of landing in a hidden field.
- On the phone, the terminal keeps its rows when Quick and the key bar overflow after a rotation, and leaves no blank band when the keyboard drops.
- On an iPad with a hardware keyboard, the phone terminal picks up a text-size change without a rotation.
- On the phone, the edit bar over a selection scrolled above the window stays inside the window.
- The file viewer's header shows the whole file name whenever it fits, hiding the folder first instead of cutting the name or drawing a lone dot.
- In Chat, Show all on a cut tool result is a compact button again, not a bar across the whole card.
- In Chat, box-drawing characters in a message bubble line up, drawn in the terminal font at the bubble's text size.
- In Chat, picking a message in Rewind no longer marks its card "Answered elsewhere", and a restored chat drops that line.
- A workspace session no longer stops at Claude's trust prompt for its repos: registering one trusts it, a linked worktree at its main repo.
- On the phone, tapping an HTML page opens it in the viewer and the share sheet, instead of doing nothing.
- A workspace session starts when the agent's command is a `.cmd` shim, such as npm's `claude.cmd`, instead of failing on the workspace note.
- On the phone, a tap on the Needs you tray right after a fast swipe reaches the card instead of being ignored for a moment.
- In Chat, the turns a Rewind dropped stay gone after the daemon restarts, and a Rewind typed in the terminal drops them too.

## v0.19.0-alpha

### Highlights

- In Chat, Rewind, /btw side questions and questions with previews each show a card you can answer from.
- On the phone, Chat's Attach button takes a photo, or sends several photos or a file into the message.
- On the phone, tapping a Linear issue opens its card, with Open in Linear.
- Session status stays right on Claude Code 2.1.330, with its file panel, a long task list or its full-screen screens up.

### Added

- A Markdown link to another file's heading, such as `notes.md#setup`, opens that file in the viewer at the heading.
- Ctrl+clicking a path found in two or more of a session's worktrees, but not its current folder, shows a menu to pick which file opens.
- Ctrl+clicking a path that ends in a GitHub-style line anchor, such as `#L4` or `#L4C2`, opens the file at that line.
- On the phone, the Desktop tabs order names an unnamed tab as the desktop does, and each row shows its repo or workspace.
- In Chat, a tool result cut at 8 KB offers Show all, which loads the rest from the transcript, on the desktop and the phone.
- In Chat, a message from another agent session or a subagent shows as its own bubble naming the sender, not as your message.
- In Chat, a /btw side question's card shows its question and, once it arrives, the answer.
- In Chat, a question whose options carry previews shows a card to answer it, with the focused option's preview.
- In Chat, an open transcript, Rewind or /btw screen shows a card with a Close button, and the message box waits until it closes.
- In Chat, Rewind's card picks a message to go back to and how to restore; a second click confirms, and rewound turns leave the chat.
- On the phone, tapping a Linear issue in the terminal, Chat or a title chip opens its card, with Open in Linear.
- On the phone, Settings › Notifications sets how long a Finished alert waits after a session goes idle, as the desktop's setting does.
- On the phone, the image viewer zooms with a pinch, pans with one finger while zoomed, and a double tap toggles fit and double size.
- On the phone, Chat's Attach button takes a photo with the camera, or sends several photos or a file into the message.
- On the iPad and the phone on its side, Hide list in a session's header gives Chat or the terminal the full width.
- On the phone, every text field, such as Add a host's name, has a Paste button.

### Fixed

- A question or permission a subagent raised no longer leaves its session waiting on you after that subagent stops.
- Session status stays right on Claude Code 2.1.330 with its file panel open, a long task list, or Rewind, transcript, /btw and sessions screens up.
- A Heads up notice quoted in Claude's reply no longer freezes the session's status, and a notice's "One moment…" no longer reads as idle.
- In Chat, a Heads up notice in a narrow terminal offers every option, and one quoted in Claude's reply no longer raises a card.
- A Heads up notice cut off by Claude Code's full-screen view keeps the session's status, and its Chat card's Show choices brings back its options.
- A subagent running for over a day, or a background shell under an older Claude Code's default mode, now counts as running work.
- On the phone, tapping a path that cannot be fetched, or whose fetch fails, now says why on the session page instead of showing nothing.
- On the phone, the hosts screen a first run adds its first host on now scrolls, so Add stays reachable above the keyboard.
- On the phone's Terminal page, a tap in a shell's command gutter now raises or lowers the keyboard like the rest of the terminal.
- A Claude you start by hand in a shell reports its status again after an earlier Claude there ends, is killed or crashes.
- On the phone, a notification tap made while Settings is open closes Settings and shows that it is waiting for its host.
- On the phone, a file or folder fetch no longer fails when Storage's Clear runs at the moment it starts.
- In Chat, a Code Mode script Claude is running shows as running right away, instead of appearing only once it finishes.
- In the phone's Chat, tapping or holding on a wrapped right- or centre-aligned table cell selects the character under your finger.
- In the phone's Chat, a tap through a selection handle no longer leaves the card under it looking hovered.
- On the phone, leaving Settings › Hosts with the add-host form open closes it, so the keyboard no longer rises over an old half-typed form.
- On the phone, a key-bar key pressed after a typed accent such as ´ sends the accent first instead of losing it.
- On the phone's Needs you tray, the options of a question it cannot answer no longer flash as if pressed when tapped.
- Answering from the phone's Needs you tray or a desktop toast reaches the right host, even when two saved hosts list the same session.
- On the phone, opening an ended session from the Needs you tray clears its card.
- A `/compact` with nothing else running no longer raises a Finished alert on the desktop or the phone.
- An agent killed mid-turn no longer raises a Finished alert, and the Needs you list and pane headers stop showing it as waiting.
- A prompt or error a session raises while still starting now shows once the sidebar lists the session, not before.
- In the phone's web app, the terminal's private cursor-position answer no longer counts as your typing or marks the session offline.
- On the iPhone, tapping a web link in a session's terminal opens it in Safari, or in the app that claims it.
- Answering one question of a multi-question card from the phone or the chat keeps the session waiting on you until the card is submitted.
- A shell whose startup script launches Claude at once now follows Claude's status from its first event.
- When turning Claude's hooks on or off in Settings fails, the switch shows the error and its last state instead of vanishing or waiting forever.
- Status hooks you start Claude with by hand keep running the current hook program, even when its copy was left read-only.
- After a restart, a named session's permission prompt reads as its own at once, instead of as a subagent's until Claude repaints its title.
- The "Make auto mode your default permission mode?" and "new MCP servers found" questions mark a session as needing you, with an answer card.
- On the phone, an offline host's card on Settings › Hosts no longer jumps on each redial.
- On the phone, the Appearance page's theme rows and text size label line up.
- On the phone's Terminal page, copying text now reaches the clipboard and shows the copied notice.
- With the phone on its side, the Needs you card takes at most half the height, so Home's rows show under it.
- On the phone and the iPad, the edit bar over a selection low on the page now sits above the keyboard instead of over it.
- On the phone, Home's Settings button and the Notifications row show an amber dot while a host's notifications need attention, such as a failed re-register.
- On the phone's Terminal page, opening Quick or closing the prompt sheet no longer resizes the session, and the keyboard no longer hides recent output.
- Esc ends Claude's turn at once, and an older interrupt no longer cuts a later turn short or raises a false Finished.
- A session whose Stop was dropped while a background agent keeps its title working now turns Idle within seconds instead of a minute.
- Installed status hooks update to the current events at Claude's next start, and a settings file with a byte order mark no longer refuses them.
- A crash or power cut while turning on status hooks no longer leaves a broken backup of your Claude settings.
- In Chat, a pasted image's message no longer leaves its file path stuck below it as unsent, on the desktop and the phone.
- A session whose Claude hangs after finishing its turn, its spinner frozen on screen, now turns Idle a minute later instead of staying Working.
- On the phone, the Chat message box draws its text at the chat's size instead of oversized.
- On the phone, buttons take less padding, so labels such as Photos and Quick show whole, and every button stays at least a fingertip wide.
- On the phone, the Chat box's Return key starts a new line, with any keyboard, SwiftKey included; Send sends.
- A burst of output no longer leaves holes in what `rustling-tulipd read` and `wait --text` show, and session status reads every line.
- Answering a subagent's question after its session's turn ended keeps the background marker, so keep-awake and the Finished alert wait for running work.
- A background marker clears when its background shell ends or an agent typed into a shell exits, so keep-awake and the Finished alert stop waiting.

### Changed

- Closing a tab of only dispatch run or subagent views, or of empty panes, no longer asks for a second click.
- The Settings window's Cancel button reads Close while you have changed nothing.
- On the phone, a question's sheet no longer covers a session's Terminal page; it waits until you switch to Chat.

## v0.18.3-alpha

### Highlights

- A question still on screen never reads Idle, and returns to Needs you when anything but your answer ends its wait.
- Sessions keep their list order after a reload or restart.
- On the phone, paste, pairing, dragging keys and the return to the foreground behave as they should.
- Linear issue cards open below their chip and read older updates in days.

### Fixed

- On the phone, Paste, Quick, Keys and Hide answer taps under a selection, and the Cut/Copy/Paste bar stays clear of the keyboard.
- The chat's model picker card shows a model's whole description when the terminal is narrow enough to wrap it.
- A question's "Review your answers" step reads as waiting on you when a task list is drawn under it.
- On the phone, the pairing code field raises the number pad instead of the letter keyboard.
- The phone's pairing dialog names the phone or iPad instead of "this PC", aligns "Have a code?", and dims the status bar and bottom strip.
- In the viewer, two-digit and longer line numbers stay on one line, and on the phone they sit clear of the screen edge.
- In the phone's host browser, rows no longer jump when a fetch starts or finishes.
- Clearing the phone's fetched files also removes the folders they leave empty.
- A Needs you card's options stay inside their boxes in the phone's narrow list column.
- Apply sends nothing on a locked Settings › Dashboard, including changes made before it locked.
- A question card keeps the space after a word like "and/or" at a row's end, while long paths and addresses still rejoin whole.
- On the phone, a key or quick reply dropped on a row's lower half lands after that row, all the way down the list.
- After the phone returns to the foreground, Home dims each host's sessions and says "Refreshing…" until their fresh list arrives.
- Sessions started together keep their list order after a reload or restart, and a session still starting never shows a vanishing row.
- A question still on screen never reads Idle after a minute, and returns to Needs you when anything but your answer ends its wait.
- Settings › Accounts says "1 account" for a single account.
- A failed account login no longer shows the CLI's "Login successful." line above its failure.
- With a terminal draft's buttons showing, the composer's note stays on one line.
- A slash command's result, such as /model's "Set model to …", shows in the chat instead of a bare command bubble.
- The chat's quick replies and model pill fit on one line in a narrower pane.
- A Linear issue card opens below its title chip instead of covering the chip and the title beside it.
- A Linear issue card reads an update older than a day in days, such as "2d ago".
- A lone shell renamed with an issue's identifier shows its Linear chip in the sidebar folder heading too.

## v0.18.2-alpha

### Highlights

- A session waiting on your answer stays under Needs you, on the phone and the desktop, when a finished background task reports in.
- Paste on the phone's Keys dock and Chat edit bar goes through iOS's own paste button, so iOS 16 and later no longer refuse it.
- A question card keeps a path or link that wraps past the terminal's width whole, and links a path written in backticks.
- On the phone, Ctrl then the keyboard's Backspace sends Ctrl+Backspace and releases Ctrl, and Ctrl then a typed C interrupts even over a selection.

### Changed

- The phone key bar sets Hide and Keyboard apart behind a divider, and the landscape bar boxes a larger session status.

### Fixed

- A reply quoting a question's review step above an input box holding your draft no longer reads as waiting on you.
- A question card keeps a path or link that wraps past the terminal's width whole, and links a path written in backticks.
- On the phone, Ctrl then the keyboard's Backspace sends Ctrl+Backspace and releases Ctrl, and Ctrl then a typed C interrupts even over a selection.
- On the phone, Back with the Terminal page's Quick dock open closes the dock first.
- A session waiting on your answer stays under Needs you, on the phone and the desktop, when a finished background task reports in.
- Settings › Dashboard's fields take no typing or paste while a newer host locks them, and Apply sends no key for that host.
- A reload lists sessions in the order they started, so rows on the phone's Home and in the sidebar no longer jump around.
- The phone's Settings › Hosts buttons are full-size touch targets, and a long-press lift in Settings › Keys' edit mode clears an armed Delete.
- A plan's title drops its heading's "#" marks on the chat card, the phone's plan sheet and the Needs you row.
- Paste on the phone's Keys dock and Chat edit bar goes through iOS's own paste button, so iOS 16 and later no longer refuse it.
- The phone reads the clipboard once per image paste, and scales a photo too large to upload to exactly 2048 pixels on its longer side.


## v0.18.1-alpha

### Highlights

- The phone's Settings › Keys lists each key as a row under a live key bar preview, with an Edit mode to delete and reorder keys.
- The phone's Needs you first is a switch beside the sort, so sessions that need you come first under any sort.
- The phone's Paste key and Chat box paste through iOS's own paste button, including any image type.
- A Mac daemon started outside the desktop session says its login Keychain is out of reach.

### Changed

- The phone's Needs you first is a switch beside the sort, so sessions that need you come first under A–Z or the desktop's tabs too.
- The phone's Settings › Keys lists each key as a row under a live key bar preview, with an Edit mode to delete and reorder keys.
- The phone's key editor previews the key as you change it, and lays each press out on two lines with a handle to reorder it.
- Dragging a key, press or quick reply to the top or bottom of the phone's Settings page scrolls the page.

### Fixed

- A Windows path in a chat answer, such as one through a `.tmp` folder, keeps every backslash, both drawn and in its link.
- A Mac daemon started outside the desktop session says its login Keychain is out of reach, instead of a bare error saving a secret.
- Settings › Linear offers Clear only for a saved key, and a refused key's line says whether Linear refused the saved key or LINEAR_API_KEY.
- A narrow chat pane whose Stop is armed drops its context label instead of squeezing the session's name.
- The phone terminal's Paste key reads the clipboard through iOS's own paste button, so iOS 16 and later no longer refuse it.
- The phone's Chat box pastes any image type, such as HEIC or GIF, and pastes the text on a host that takes no uploads.
- On an iPad, the Chat box's Paste keeps working while a sheet covers only the session list.
- The phone's paste button comes back after a theme change, and grabbing the Chat box's end selection handle low no longer pastes.
- The phone's pinned host header updates as soon as the Home list changes without a scroll, such as when a Needs you card appears.
- The phone's Chat box keeps its keyboard button, now labelled Hide, inside the button row while the keyboard is up.

## v0.18.0-alpha

### Highlights

- Settings › Linear saves a Linear API key on the host, turns issue links on or off, and tests the key.
- The phone's session list sorts A–Z, needs-you first, or by the desktop's tabs, and names each session's host.
- The phone's Chat box selects text with an edit bar, pastes images and sends pictures from Photos.
- A chat's header shows how much of the session's context is used, on the desktop and the phone.

### Added

- On a Mac, saved secrets (secret environment rows and the Dashboard summarizer's key) are kept in the login Keychain.
- Linear issue chips show on the Dashboard's session titles and on subagent and dispatch-run rows in the Dashboard and the sidebar.
- Settings › Linear saves a Linear API key on the host instead of an environment variable, turns Linear issue links on or off, and tests the key.
- The phone's session list can be sorted A–Z, with sessions that need you first, or grouped by the desktop's tabs on that host.
- The phone's Chat box selects a word on a double tap or long press, with drag handles and a Cut, Copy, Paste and Select All bar.
- The phone's Chat box pastes an image from the clipboard, and its Photos button sends a picture from the photo library.
- Paths in chat answers and question cards are links that open the file, drawn in their own colour on the desktop and the phone.
- A chat's header shows how much of the session's context is used, on the desktop and the phone, coloured as the Dashboard colours it.
- With several hosts, the phone's session rows and Needs you cards name their host, and each host's header stays in view while scrolling.

### Fixed

- A Linear team created after the app started is picked up within five minutes, or at once when Settings › Linear's Test is pressed.
- On the phone, a slash command such as /reload-plugins is no longer underlined as a path that opens nothing.
- The chat shows Submit and Cancel at a question's review step with current Claude Code, and answering one of several questions keeps the session waiting for you.

### Changed

- A session row on the phone shows a › and a pressed highlight, so it is clear the whole row opens the session.

## v0.17.1-alpha

### Fixed

- A pane keeps loading a session's earlier output until the host answers, waiting longer between tries, instead of giving up after two.
- Log in again and Log in a new account work when Settings › Claude's launch command names a shell function or alias.
- On a Mac, Linear issues open in the Linear app when it is installed, not always in the browser.

## v0.17.0-alpha

### Highlights

- The phone app runs on the iPad and in iPhone landscape.
- The phone opens, browses, keeps and shares host files.
- The chat composer completes commands and files, takes attachments, and switches the session's model and effort.
- Linear issue identifiers link to their issues in the terminal and in session titles.

### Added

- Turning an iPhone on its side fills the screen with the session's terminal, with Back and the session's status in its key bar.
- The phone app runs on the iPad and in iPhone landscape, with the session list beside the selected session; the terminal redraws when turned.
- On the phone, tapping a path in a session's chat or terminal opens the file in the viewer or the folder in the browser.
- A Settings › Accounts row whose sign-in was refused has a Log in again button, which signs that account in again.
- The phone's file page has Share, opening the iOS share sheet to save the file to Files, AirDrop it or open it elsewhere.
- The desktop chat's Quick replies row opens with the session's model and effort, such as Opus 5.5 · high.
- Clicking the model pill opens a model picker in the chat that switches this session's model or steps its effort.
- The phone browses a host's folders: walk them, show hidden entries, tap a file to open it, or long-press a folder to fetch it.
- A session title naming a Linear issue shows it as a chip in its state colour; hovering shows the issue, clicking opens it.
- Linear issue IDs and links in the terminal are underlined; resting on one shows its card, and Ctrl+click opens it in Linear's app or browser.
- The desktop chat composer has a row of Quick replies, such as "continue" or "yes", that send in one click.
- Typing @ in the chat composer, on the desktop or the phone, lists the session's matching files, and picking one inserts its mention.
- Typing / in the chat composer, on the desktop or the phone, lists the session's commands and skills, marking those that open in the terminal.
- The desktop chat composer takes attachments: paste an image, drop files on the chat or pick them with Attach, and their paths join your message.
- A terminal draft's Pull and Send now come with Clear, which empties the prompt box, pasted text and images included, once you confirm.
- The phone keeps fetched files, deletes copies unopened for 30 days, and shows their size with a Clear button under Settings › Storage.
- A file fetched on the phone opens in a viewer page with code highlighted, Markdown rendered and images fitted; other files show name and size.
- Reopening a kept file on the phone fetches it again when the host's copy changed, and marks it possibly stale when the host is unreachable.
- On the phone, tapping a terminal program that takes mouse clicks clicks it without raising the keyboard; the key bar's Keyboard key raises it.
- Slash commands and skills you run, such as /nextup, show in the chat as your message.

### Fixed

- Ctrl+click on a path printed under a full-width path opens that path, not the one above it, and a prompt under a path no longer underlines.
- Settings › Accounts keeps every account's usage readable in a narrow window: reset times no longer wrap a letter per line, and buttons wrap instead.
- A phone's Needs you notification now goes away once its wait is answered on another client, even when iOS drops that wait's update.
- The accounts popover keeps its title and Auto-switch controls on screen in a short window, and its account list scrolls.
- A failed account login's message now reads after the login's own output, not above it.
- A fetched folder that holds one file now says "1 file", not "1 files", while it fetches and once it is done.
- The phone's key editor shows a "Key label" hint in its empty label field.
- The phone's chat shows a question's final Submit or Cancel step even when the terminal is too narrow or short to show its tabs.
- Raising the phone's keyboard over a session's terminal no longer shrinks it, so the chat keeps reading Claude's questions; drag to see hidden rows.
- Needs You stays until you answer: opening the session, a Code Mode script's result or the agent's turn ending no longer clears it.

### Changed

- The phone's Composer Quick replies now send as chat messages, waiting while a question or draft is showing or the host is offline.

## v0.16.0-alpha

### Highlights

- Ctrl+click fetches any file or folder the host can read, not only those inside the session's folders.
- Subagent and dispatch run panes select and copy text, open links with Ctrl+click, and draw in the terminal's font.
- Each Claude account shows its extra-usage spend and prepaid balance, and can opt in to spend its credits.
- The phone app's Settings edits and reorders its Quick replies and arranges its keys, including chords like Ctrl+B.

### Added

- The Rebind dialog can bind only a host's sessions that have no pane yet, leaving the tabs you arranged as they are.
- Each Claude account in the accounts panel and Settings › Accounts shows its extra-usage spend and its prepaid credit balance.
- Settings › Accounts can let an account spend its prepaid credits once every account's usage is used up.
- Select text in a subagent or dispatch run pane by dragging or double- or triple-clicking, and copy it with Ctrl+C.
- Ctrl+click a path or URL in a subagent or dispatch run pane to open it, or Ctrl+Shift+click for the link menu, as in a terminal.
- On a host that supports it, Ctrl+click fetches any file or folder the host can read, not only those inside the session's folders.
- Source Control and a shell pane's repo chip follow a plain shell that changes folder into another registered repo.
- The phone app's Settings › Quick replies edits, removes, restores and reorders the Quick dock's replies and their groups, for agent sessions and shells.
- The phone app's Settings › Keys arranges and edits the key bar and Keys dock, and adds keys that send a chord like Ctrl+B.

### Fixed

- Fetching a file from a remote host no longer hangs on a stalled network drive, a pipe, or a file that keeps growing.
- A subagent waiting on its own background command stays in the sidebar while finished subagents are hidden, instead of vanishing and flickering back.
- A follow tab's lines no longer slide under its header's border while it follows a long file.
- The sidebar's Sessions header stays one row tall when the collapse-all button appears, with its title whole at the default width.

### Changed

- Notifications and their sounds now show while a full-screen app or game is in front; Do Not Disturb and presentation mode still hold them.
- Subagent and dispatch rows in the sidebar now draw All comfortable, Finished compact or All compact, chosen in Settings › General.
- A subagent or dispatch run pane now draws its transcript in the same font, size and line spacing as the terminal beside it.

## v0.15.0-alpha

### Highlights

- Follow in tab opens a tab that tails a file live, on any host, from a terminal's file path or a Chat file link.
- Chat can pull a draft from the terminal's prompt box to edit or send it as is, and offers Claude's suggested next prompt.
- Closing a tab with running sessions asks whether to keep them running or stop them.
- Chat draws each Code Mode script as one line with its description, time and the calls it ran.

### Added

- Ctrl+Shift+click a file path in a terminal or Chat file link for Follow in tab, a tab that tails the file live on any host.
- A file link in a Chat answer now opens the file when clicked.
- Chat can pull a draft left in the terminal's prompt box in to edit, or send it as it stands.
- Chat shows Claude's suggested next prompt above the message box, to send with one click or pull in to edit.
- Closing a tab, or closing the other tabs, that show running sessions now asks whether to keep those sessions running or stop them.
- On macOS, the Dock icon shows how many sessions need you, or how many finished unseen while none do.
- Choose in Settings whether finished subagents stay in the sidebar, how many and for how long, and whether their rows draw compact.
- Choose where the app's toasts appear: any of eight spots around the screen's edge, in Settings › Notifications.
- Settings › Remote access tells you when Tailscale is slow to answer, while remote access keeps serving.
- A button beside the sidebar's Sessions title collapses or expands every session's subagent and dispatch-run rows at once.
- Chat draws each Code Mode script as one line with its description, time and the calls it ran, and a failed script's error under it.

### Fixed

- Open containing folder on another computer's file now fetches that file's whole folder and shows the file in it.
- Chat's Tail boxes show a log that only grows, instead of staying on "No output yet" until the file is rewritten.
- Ctrl+click on a web address written without `https://`, such as a `claude.ai/…` link, now opens it in the browser instead of looking for a file.
- Rebinding a machine's sessions, or opening them from the first-connect layout chooser, now fits each session to its new pane at once.
- Connecting or pairing from another device no longer waits while the host sends phone alerts and tidies their subscriptions.
- A window you switch to now fits the sessions it shows to its own panes, even when another computer sized them last.
- Answering a question from a toast, the Dashboard or the phone works again when Claude draws the question's box indented.
- A session in a tab or split you haven't opened yet fills its pane to the bottom when first shown, instead of leaving blank rows.
- Another computer on your tailnet stays connected while the host PC is busy, and gets straight back in when it reconnects then.
- A selected choice in a question card with several answers keeps its description readable, instead of fading into the filled button.
- Chat sends your message when Claude's prompt box shows only its suggested next prompt, instead of calling it a draft.

### Changed

- Chat's Tail boxes follow any file the computer can read, such as a log in a Temp folder, and any number of files at once.
- Compact Chat folds Code Mode scripts into their tool group, counted as scripts, with each script's own tool calls kept under it.
- The desktop app now draws with the same updated toolkit the coming iPhone app uses, so text and row spacing look slightly different.

## v0.14.0-alpha

### Highlights

- Dispatch runs and subagents nest under their session in the sidebar, and a pane following one shows its full transcript.
- Unbind every session of one machine, or rebind them into new tabs by a layout.
- The status bar shows CPU and RAM for this PC and the remote hosts you pick.

### Added

- Unbind every session of one machine, or rebind them into new tabs by grid, side by side, stacked, or that machine's own layout.
- Dispatch runs and subagents nest under their session in the sidebar, a run's own subagents under the run; a chevron folds them away.
- Right-click the version in the status bar to check for updates at once; it says when you're up to date or why it couldn't check.
- Settings › General decides whether the first click on an unfocused pane also acts in it (the default) or only focuses it.
- A pane following a dispatch run or subagent shows its transcript like Claude Code's terminal: replies, tool calls and their output, which a click expands.
- The status bar shows CPU and RAM for This PC and remote hosts you pick by right-clicking the pills; a busy machine turns amber.

### Fixed

- Queued gates in the Gates panel show the command they will run, not the gate wrapper's own arguments.
- A followed dispatch run's recent actions no longer fill up with hook and thinking-token lines that pushed out its tool calls.
- Hovering a dispatch run or a subagent in the sidebar shows its full task name first, as a session's hover does.
- Moving a tab's last pane to another tab now shows that tab with the moved pane focused, instead of jumping to the first tab.

## v0.13.0-alpha

### Highlights

- Dispatch runs show in the sidebar tagged DS, and a pane can follow one with its cost, tokens, recent actions and a Stop button.
- The Dashboard lists the dispatch runs a session started under that session.
- A blue count on the taskbar, the tabs and the Sessions icon shows sessions that finished while you weren't looking.
- Ctrl+clicking a file path in a terminal opens it in its app at once.

### Added

- A blue count on the taskbar, the tabs and the Sessions icon shows sessions that finished while you weren't looking; looking at one clears it.
- Dispatch runs show in the sidebar under their repo, workspace or folder, tagged DS; clicking one opens a tab that follows it, dragging one onto a pane follows it there, and its menu stops it.
- A pane following a dispatch run shows its title, cost, tokens and recent actions with a Stop button, and keeps them with its run folder once the run ends.
- The Dashboard lists the dispatch runs a session started under that session, and its now line says when the session is waiting on one.

### Fixed

- A phone alert no longer goes out, or counts in the badge, for a session closed a moment before.
- One slow or unreachable push service no longer delays alerts to your other devices.
- Connecting or pairing from another device no longer waits while a phone saves its alert settings.
- The Claude accounts popover and Settings › Accounts line up every usage bar and percentage, whatever the limit's label.
- Ctrl+clicking a path ending in `#anchor` or `?query`, like `index.html#q1`, opens it, and a web page opens in your browser at that anchor.

### Changed

- Ctrl+clicking a file path in a terminal opens it in its app at once; Ctrl+Shift+click offers its app, the viewer or its folder.
- The tab you are looking at now stands out lighter than the other tabs, with an accent bar along its top.

## v0.12.1-alpha

### Highlights

- Settings' Install hooks, Accounts, Appearance and the Dashboard's stored key wait for OK or Apply, and Cancel leaves them as they were.
- With Claude's vim editor mode on, sessions show the right state and Chat answers land as text.
- Popovers, menus, dialogs and tooltips are wider, so their text fits on fewer lines.
- A session started with a first prompt on a cmd host, such as the phone's New session, stays open.

### Fixed

- On macOS, Go to pane on a toast brings the app to the front when another app is in front.
- A session started with a first prompt on a cmd host, such as the phone's New session, stays open instead of answering once and ending.
- The sidebar's Tabs view lists sessions from other computers shown in a tab, each with its computer's name beside it.
- On the phone's Home, starting Launch last or New session clears an earlier refusal of the other kind shown for that repo or workspace.
- A Claude session in bash mode whose reply quotes a question's footer reads as idle, not waiting on you, with no question in Chat.
- With Claude's vim editor mode on, a session running a background shell shows as background, and a narrow pane's question as waiting on you.
- A session whose subagent asks for permission keeps waiting on you, without a brief false Idle or a second alert before the dialog draws.
- With Claude's vim editor mode on, an answer typed from Chat into a question's own-answer field lands as text, even after an Esc.

### Changed

- Settings › Claude's Install hooks switch waits for OK or Apply, and Cancel leaves the hooks as they were.
- Settings › Dashboard's Clear is Delete stored key: it waits for OK or Apply and deletes only the shown provider's key; Test uses the applied settings.
- Removing a saved Claude account in Settings › Accounts asks you to confirm first.
- Settings › Accounts' names, order and auto-switch settings wait for OK or Apply, and Cancel leaves them as they were.
- Settings › Appearance and the Themes picker's Use preview at once but save only on OK or Apply; Cancel puts the saved look back.
- The Connections panel, context menus, confirm dialogs, the undo shelf, tooltips and Settings' host list are wider, so their text fits on fewer lines.

## v0.12.0-alpha

### Highlights

- Update another computer on an older release from the Connections dialog, over the tailnet or SSH, and tell your connected clients to update.
- Start sessions from the phone's Home: launch a repo's last launch again, a preset, or `/nextup` in any repo or workspace.
- Choose Claude's effort level when starting a session, with Fable among Claude's models.
- Questions, toasts, the Dashboard and Accounts show their whole text, wrapping it, instead of cutting it to one line.

### Added

- A session's screen on the phone shows its running subagents, background shells and next wake-up, as the desktop's strip does.
- A tab you haven't named shows the repos and workspaces of the sessions in it, everywhere its name appears; a tab you renamed keeps its name.
- An account's Fable 7-day limit shows beside its overall 7-day one in Accounts and Settings, whenever it is in use.
- The Dashboard shows each subagent's model and effort level after its name, such as "Opus 5.5 · high".
- Ctrl+clicking a file path in a terminal offers a menu: open it in its default app, open it in the viewer, or open its folder.
- On the phone's Home, Launch last starts a repo's or workspace's last launch again; a dropped connection never starts it twice or reports a launch that started as failed.
- The phone's answer sheet for a plan shows the plan itself above its buttons, scrolling on its own when it is long.
- Choose Claude's effort level, from Low to Max, when starting a session or as a default in Settings; Fable is offered among Claude's models.
- Claude's question about a new MCP server in a project shows as a card in Chat and on the phone, with its three choices as buttons.
- Add your own command-line arguments to a session in the spawn dialog's Advanced section; Duplicate and Launch last repeat them.
- On the phone's Home, New session starts `/nextup` in any repo or workspace, even one never launched before.
- On the phone's Home, Presets lists a repo's or workspace's presets and launches those that need no typing, showing each launch's progress.
- Connections and Settings show the release each host runs, and mark a host on an older release than this app as Behind.
- When another device updates this PC, the app counts down 10 seconds, says who asked, offers Cancel, then reopens after the update.
- Update a computer on an older release, over the tailnet or SSH, from the Connections dialog: confirm, and a notice follows it until it returns.
- From This PC's row in Connections, tell every connected client to update: each counts down 10 seconds with Cancel, and phones reload.
- Updating a host warns when the release ends its sessions or breaks the connection, and this app then updates itself right after the host.

### Fixed

- Ctrl+clicking a file path that runs onto a second line inside one of Claude's boxed dialogs opens the whole path, instead of only its first line.
- A plan, permission or question card shows in Chat as soon as Claude asks, instead of most of a second after the session turns to waiting.
- Answering a subagent's question in front of Claude's own no longer drops Claude's question for a moment, and a subagent's question answered before it showed stops showing as needing you.
- With Claude's vim mode on, a question whose cursor sits on "Type something" keeps showing as needing you, and its Chat card stays up.
- A prompt you answer or dismiss from the keyboard while subagents are busy now stops showing as needing you at once, and so does a turn you end with Esc.
- A session whose reply quotes a question's footer no longer shows as needing you, and pressing Esc on a question with such a quote above it now ends the wait.
- In a narrow pane, the branch name keeps a few characters before the session's name starts to shorten, instead of shrinking to a sliver.
- On the phone, a chat scrolled to the bottom stays there when the keyboard, the key bar or the Keys and Quick docks open.
- The phone's Home lists a group's sessions in the same order as the desktop each time it connects, instead of a new order after a relaunch.
- A session started with a first message in a folder Claude hasn't trusted yet waits until you answer Claude's question about trusting the folder, from Chat or the phone, then sends it, instead of closing Claude.
- Play in Settings › Notifications plays the sound you just picked, instead of the one saved before.
- When resuming an abandoned session fails, the phone shows why on that session's row.
- Keyboard shortcuts work in a window with no tabs before the first click, including right after choosing Start empty.
- Connecting to another computer no longer offers a layout choice that opened nothing; its sessions start in an empty layout.
- `rustling-tulipd spawn --repo` refuses a repo that belongs to a workspace, naming the workspace, instead of making a session filed under Detached.
- The phone shows a session with subagents or background shells running as Working in the background instead of Idle, and a starting, inactive, abandoned or orphaned session by name.
- A session you place in a pane takes that pane's size at once, instead of keeping its old size until the pointer moves over it.
- A session whose task name is too long for its pane no longer reads as finished mid-turn, so no false Finished notice fires.
- A question whose answers have previews no longer offers answer buttons in a toast or on the Dashboard that could only fail; it offers Go to pane.
- The What's new window shows a scrollbar when its notes run longer than it can show.
- A damaged settings file no longer copies its contents, which could include a secret, into the log.
- A click that focuses a pane or the window, or dismisses the jump palette, no longer reaches the program, so it can't answer a question.
- A settings file that isn't valid text keeps a copy instead of being overwritten, and a failed reset of your settings is tried again.
- A tap in the phone's terminal no longer drops a session out of Needs you while its question is still up.
- Keys typed into the phone's terminal while it can't send now show Offline on the session bar, as a chat send does.
- A phone app put away just as its host refused its pairing waits until it is opened again before it reconnects.
- Switching the phone's session screen to Terminal and back keeps the chat where you had scrolled it, instead of jumping to the newest row.
- While a reply streams on the phone, earlier answers keep their sideways scroll and any text you selected in them.
- A session left open in the phone's terminal no longer wakes the phone four times a second once it has loaded.
- The phone's Notifications switch no longer spins forever when the app's service worker never started; it says to reopen the app.
- The phone app opened offline right after installing it now loads styled and working, instead of as a bare page.
- A permission toast shows its whole command, wrapping it and growing to fit, instead of cutting it to one line.
- The Needs you list shows a session's whole question, wrapping it, instead of cutting it to one line.
- Accounts and Settings › Accounts show an account's whole email and reset times, wrapping them, instead of cutting them off.
- The undo shelf shows its whole message, wrapping it, instead of cutting it to one line.
- The Dashboard shows the whole of what a session is doing or waiting on, wrapping it, instead of cutting it to one line.
- A long footer status shows in full on hover, and long names in the jump palette and Themes end in "…" instead of cutting mid-letter.
- Unfocused panes dim alike whether their accent comes from the theme or a chosen colour, and each pane's header carries a fade of its accent.
- A question too tall for its pane can be answered from a toast or the Dashboard instead of being refused, and its Chat card shows the whole question.
- The Connections dialog's rows and headings no longer run together when the Add host form leaves them little room; the list scrolls instead.

### Changed

- After the client crashes, is ended from Task Manager or loses power, the next start asks whether to open your saved tabs or start without them.
- The Trusted checkbox is gone: choose Bypass permissions instead, and Launch last relaunches it without asking you to confirm; saved trusted launches carry over.

## v0.11.2-alpha

### Fixed

- Ctrl+clicking a path written in parentheses before a colon, such as `(X:\dev\page.html):`, opens the file instead of failing to find it.

## v0.11.1-alpha

### Fixed

- A Ctrl+click from another computer fetches a file from any git worktree of the session's repo, and says why when a path is outside them.

## v0.11.0-alpha

### Highlights

- The phone app opens each session as a chat, with a live terminal, a Needs you tray and notifications when a session needs you or finishes.
- Answer a question or permission prompt in your own words from Chat's cards or a toast.
- Ctrl+Shift+P opens a jump palette to go straight to any pane, tab, session, repo or workspace.
- A crash at start-up now says what happened, and the client always opens, closing your tabs only if it crashes twice in a row.

### Added

- Open a shell on any connected computer from the jump palette (Ctrl+Shift+P, "Open shell on …") or from its row in Connections.
- On Windows, a question or permission toast has a text box for your own answer: type it and press Enter, without opening the session.
- Paste an image with Ctrl+V, or drop files onto a terminal, into a session on another computer: they are copied there and their paths pasted.
- Your phone gets a notification when a session needs you or finishes, even with the phone app closed: turn it on from the Notifications button on the phone app's Home.
- Phone notifications wait while you're at your computer, and a session still waiting on you reaches your phone when you walk away; turn it off with "Hold while I'm at my computer".
- The phone app opens a session as a chat: read the conversation with its formatting, send messages, answer prompts from a bottom sheet, and send keys and quick replies.
- The phone's session screen has a Terminal toggle: the live terminal with a key bar (Esc, Tab, arrows, a sticky Ctrl, Quick), and plain shells open straight on it.
- The phone app's Home lists your sessions grouped as on the desktop, with a Needs you tray to answer prompts in one tap, and Stop and Resume on each session.
- The phone app's Home Screen icon shows how many sessions need you, kept up to date while the app is open.
- The phone app pairs itself: tap Ask to pair, approve the phone on your computer, then scan the code it shows or type it; the phone stays paired across launches.
- Ctrl+Shift+P opens a jump palette: type to find any open pane, tab, session, repo or workspace, and Enter goes straight there.
- A Ctrl+clicked file fetched from another host shows its size, progress and a progress bar in its toast, with Cancel until the download is done.
- Add repo accepts any folder: one that is not a git repo shows as DIR and opens sessions in place, with no worktree or branch choice.
- A narrow pane header moves its buttons from Pop out onwards into a ⋯ menu, so the session's name stays readable; Close stays put.

### Fixed

- A crash at start-up now says what happened, and a second in a row opens with your tabs closed and a copy of them kept.
- A damaged saved state now loses only the bad entries, keeping your other repos, workspaces and tabs.
- Chat and the phone show a Heads up notice's later steps as buttons, including the step after Dismiss.
- A session stays counted as Needs You while its prompt is up, whatever you click or press, until the prompt is answered or goes away.
- A question stays answerable when a tool beside it finishes, and the phone no longer says a question needs your permission.
- Phone Finished notifications no longer fire while a session is still working, thinking or running background work, and wait 5 seconds as the desktop does.
- Split down and Split right split the pane you asked for, even in a tab you rearranged, instead of adding a pane in the middle.
- The client no longer crashes when a Dashboard line or a label starting with a non-English letter is cut short with `…`.
- Answering a long question from a toast, the Dashboard or the phone's Home now works instead of failing with "the prompt is no longer up".
- Esc in desktop Chat interrupts a running turn, as it does in the terminal and on the phone.
- Restarting a session whose pane showed Chat or Summary brings the pane back on that view, not on the terminal.
- Summary names a turn started by a paste after its text, and no longer lists an interrupt as a turn of its own.
- Chat's plan card shows the plan's text when Claude's plan is too tall for the terminal to show.
- A tool result too long for Chat now ends with how many lines or characters were cut, instead of stopping mid-word.
- A prompt you send while Claude is busy shows below the turn it waits on, on the desktop and the phone, instead of above it.
- A reply streaming into Chat no longer breaks into stray paragraphs or gains blank lines inside its code blocks.
- After `/compact`, Chat shows the next reply once, with no row left stuck on "writing".
- A long paste in Chat shows as its text, without Claude Code's pasted-content tags around it.
- Chat answers keep their single line breaks, so a list of lines no longer runs together into one paragraph.
- A tool with nothing to summarise is named once in Chat, not twice, and a PowerShell call shows its command.
- Settings › Remote access stops showing a phone as Connected as soon as its connection ends, including when you switch Remote access off.
- Chat reads Claude's permission prompt in a named session again, so it shows the prompt's card instead of "Can't read the prompt box right now."
- Allow from the phone works on an Edit or Write prompt, and Deny still works when Claude leaves stray characters on the No option.
- Pasting an image into a Claude pane on Windows works: with an image on the clipboard, Ctrl+V sends Claude its own image-paste key.
- A window connected to another computer shows that computer's Claude accounts in Settings › Accounts and the footer, and can switch them; adding, removing and renaming stay on the computer that runs them.
- A right-click in a terminal pastes this computer's clipboard, even in a session on another host; Shift+right-click still reaches programs that use the mouse.
- The Gates view and its footer pill show only on a computer with the gate installed, not on one where only old gate files remain.
- A Nushell pane's command dots sit on each prompt's own row, so no stray dot is left after `clear`, and Copy command, Re-run and the prompt jumps work there.
- The Connections dialog shows each host's details whole, wrapping between them instead of squeezing "4 sessions" into a column one letter wide, and a failed tailnet scan's error sits on its own lines under its heading.
- A long folder path in Open a shell, or long text in any one-line field, stays inside its box and scrolls to follow the cursor instead of running under Browse.
- Clicking a Needs you or Finished toast, the Windows notification or the app's own, now shows that pane's tab and gives the pane keyboard focus.
- A session whose agent exits back into its shell keeps its name in the sidebar instead of switching to the shell's folder.
- The account login session reads "Log in a new account" in the sidebar, not its run id, and has no Add repo banner.
- A session whose agent has exited no longer shows the green waiting ring or counts as waiting in the footer.
- Once an agent started by hand in a shell exits, `rustling-tulipd sessions` shows a plain shell again and the pane drops the agent's title.
- A Claude started by hand in a shell, or a session whose transcript folder is still new, no longer fills the daemon log with errors and warnings.

### Changed

- Session names in the sidebar are smaller than their repo or workspace name, so the name that holds them reads as the heading.
- Chat's question, plan and permission cards each have a text box for your own answer, replacing the composer's "Yes, and tell…" and "No, and tell…" buttons.
- A background tab's right-click menu no longer offers Rearrange panes; the active tab and popped-out tabs still do.
- A toast shows its whole question and every answer, one per row with Claude's description under each, and grows to fit them.
- Toasts and notifications name the session's repo or workspace beside their title, so you can tell which project is asking.

## v0.10.2-alpha

### Fixed

- In a wide Chat pane, every message after a very long one, such as a pasted build log, can be scrolled to.
- On macOS, a Mac you approved for remote access stays approved after the app quits or updates, instead of asking to pair again.

## v0.10.1-alpha

### Fixed

- On macOS, an app opened from Finder or the Dock lists your tailnet's devices in Connections, instead of an error that Tailscale's output does not parse.

## v0.10.0-alpha

### Highlights

- rustling-tulip now runs on Apple silicon Macs, as a signed and notarized .dmg that updates itself.
- Save several Claude logins, see each one's usage in the footer, and switch accounts by hand or let auto-switch do it.
- On Windows, a Gates view shows this PC's gate slots, queue and recent runs, and sets each pool's slot count.
- Pick each host's default shell, and a Claude you start by hand in a shell gets Chat and Summary too.

### Added

- rustling-tulip now runs on Apple silicon Macs, as a signed and notarized .dmg that updates itself.
- On Windows and macOS hosts, the footer shows the Claude account in use and its usage; click it to switch accounts, set auto-switch and see when they run dry.
- Settings › Accounts lists your saved accounts to switch, rename, reorder, remove or add, and sets auto-switch's threshold, cooldown, strategy and forecast window.
- Settings › Accounts can log in a new account: the sign-in runs in a terminal session in the sidebar, and the account joins the list once it ends.
- A toast tells you when auto-switch changes accounts, finds every account used up, or stops; Settings › Notifications › Account switches turns them off.
- On Windows, a Gates view on the rail and a footer pill show this PC's gate slots, waiting gates and queue, and set each pool's slot count.
- The Gates view lists the last two hours' gated runs with how each ended, and the last seven days' most frequent passed commands.
- Each gate row in the Gates view shows its command's usual time beside its own, and the footer's Gates pill names a run that failed in the last ten minutes.
- Settings › General picks each host's default shell for new sessions, from its installed shells or a custom command.
- The new-session dialog's Target list narrows as you type, matching repo and workspace names in part, so "ya" finds yaat.
- With Nushell or fish as the default shell, new Claude sessions start inside it, like PowerShell, cmd and POSIX shells.
- Settings › Claude can install the app's hooks in Claude Code's user settings, so a Claude you start by hand in a shell reports its conversation and status.
- A plain shell where you start Claude yourself, by name, an alias or a wrapper like a pwsh function, gets Chat and Summary while Claude runs.
- On macOS hosts, programs that ask the terminal for its colours, such as bat and delta, get your theme's, so they pick light or dark styles to match.
- On macOS, Restart to update replaces the app in place and relaunches it, and the old copy is removed at the next launch.
- On macOS, Needs you and Finished notifications show as the app's own toasts at the bottom right, without taking focus.

### Fixed

- On macOS, Cmd+C and Cmd+V copy and paste in terminals and text fields, and Ctrl+C always interrupts the program.
- On macOS, remote access finds the Tailscale app's command-line tool, or Homebrew's, when the app is opened from Finder or the Dock.
- Settings › Remote access's "Start the daemon when I log in" waits for OK or Apply like every other setting, and Cancel leaves it as it was.
- On macOS, an app opened from Finder or the Dock finds Claude, node, git and gh on your login shell's PATH.
- Opening a subagent's view in Claude no longer raises a false Finished notification or drops the session's background-work ring.
- Chat no longer flashes "The prompt box has a draft" right after you send a message.
- Dragging a remote host's session when that host drops now shows at once that the tabs and panes won't take it.
- The Connections dialog wraps a long tailscale error and a saved host's session count instead of cutting them off.
- Settings' keep-awake row names the selected host instead of always saying "this PC".
- With several hosts in the sidebar, This PC's "No repos or workspaces yet" note sits under This PC's header, not above every host.
- The new-session dialog's Target list keeps its highlighted row in view, and a click inside the list no longer closes it.
- Ctrl+click opens a whole terminal path that holds spaces, or wraps inside a themed Claude reply box, once the file is found.
- A toast with a long title now wraps inside its card, so its close button stays reachable.
- A pane header's tooltips now open below the header, so they no longer cover its Terminal, Chat and Summary buttons.
- In a narrow sidebar or at a large text size, the sidebar header's All/Active and Repos/Tabs switches move below the title instead of running past the edge.
- Fetch toasts name an SSH host as you typed it, and a click on a path link shows its toast at once.
- A folder fetch's progress keeps moving while it finishes, drops Cancel once it can't stop, and stays closed when you close it.
- A link to a repo root missing on the host now says the folder is not there, not that it is outside the repo.
- A connecting host's sidebar header no longer runs "Connecting…" into + Repo, and the sidebar's view switcher fits at the largest text size.
- At the largest text size a pane header's provider, host and +N chips shorten before the pane title does.
- Settings' host list has its own HOST heading, and an offline host is dimmed like it is in the sidebar.
- Text fields in dialogs and menus sit on the dialog's lighter inset, and the side rail, sidebar launch and tab close icons brighten on hover.
- A remote host's Claude sessions keep their titles while the host reconnects, instead of showing "Claude Code".
- Italic terminal text at the Medium and SemiBold weights now matches the weight of the text around it in Geist Mono, JetBrains Mono and Cascadia Code.
- A session you left in Chat or Summary reopens there when a duplicate host is dropped and its panes move to the host that runs them.

## v0.9.0-alpha

### Highlights

- Ctrl+click a folder path in a remote host's terminal to fetch the whole folder, or fetch a fetched file's whole folder from its notice.
- Settings has a search box that finds any setting, and OK, Apply and Cancel so changes wait until you confirm them.
- The chat stays a readable width, sets each final answer apart, and folds runs of tool calls into one line in Compact mode.
- The installer and the app are signed with a verified publisher, and update notices show what's new since your version.

### Added

- The Windows installer and the app's programs are signed with a verified publisher, so Windows names who made them.
- A What's new button on the update notices shows the release notes for every version since the one you last had.
- A file name after a full path on the same terminal line opens from that path's folder, so `d.html` after `x:/a/b/c.html` opens `x:/a/b/d.html`.
- Settings > General has a Chat section to pick Compact or Comfortable and set the chat's maximum width.
- The chat column stays a readable width on wide panes, and each turn's final answer is set apart in its own box.
- The chat's new Compact mode, on by default, folds a run of reads, searches and commands into one line you can open, like the terminal does.
- Settings > General has a Diagnostics section with a Detailed logging switch that records why sessions change status, and an Open logs folder button.
- Settings has a search box that finds a setting on any page, with match counts per page and the match highlighted; Ctrl+F jumps there.
- Ctrl+clicking a folder path in a remote host's terminal fetches the whole folder, with progress and Cancel, leaving out `.git`, `node_modules` and caches.
- A fetched remote file's notice offers Fetch whole folder for its folder, and a fetched folder's notice offers Reveal to show it in Explorer.

### Fixed

- The new-session dialog keeps its fields, agents and worktree preview right when its target moves between hosts.
- A remote host's preset wizard no longer closes when This PC reconnects, and closes when its own host goes offline.
- A PC whose app data was copied from another machine no longer shows up as "Same daemon as" that machine.
- When Stop can't stop the background service, the app now says why instead of acting as if it stopped.
- The new-session dialog greys out a host the moment it goes offline and says "{host} is offline" for it, without losing what you typed.
- A remote host no longer flashes "No repos or workspaces yet" in the sidebar while it is still connecting.
- A remote repo's menu now says Explorer and VS Code aren't available for a remote host, instead of saying it has no folder.
- Settings no longer offers Manage worktrees while a remote host is chosen, where it opened This PC's worktrees instead.
- A mistyped `rustling-tulipd` command now prints a usage error instead of starting the daemon, and `rustling-tulipd -V` prints its version.
- Stopping the daemon as administrator after an administrator daemon crashed now clears its leftover handshake instead of refusing to stop.
- Retiring or stopping the background service never force-closes a program that doesn't own the service's connection.
- Reconnecting to one host no longer drops another host's worktree cleanup prompts or running preset launches.
- A remote host's layout question closes as soon as another window answers it.
- Forgetting a host in one copy of the app no longer closes that host's panes in another copy connected to the same machine.
- Ctrl+Left and Ctrl+Right now move a word at a time, and other Shift, Alt and Ctrl combinations with arrows, Home, End and F-keys reach programs.
- Ctrl+Backspace now deletes the previous word in a session, as it does in Windows Terminal.
- A Claude session with an MCP task or a monitor still running no longer shows as Finished, just as with a background shell.
- When the app's background service fails to start, the app now shows the reason instead of only saying it timed out.
- A session that fails to start no longer leaves its agent or shell running unseen in the background.
- Pop-out windows keep their places and follow their sessions correctly when several connections reach the same machine.
- The new-workspace dialog no longer closes or shows an error because of another host's reply, and a remote session's name uses its own host's agent names.
- An SSH host given by an IPv6 address keeps its pinned repo and collapsed panels in Source control.
- An administrator daemon now keeps running the session helper it started with, so a file swapped into the install folder later never runs as administrator.
- A remote repo's menu, Launch last, presets, Stop and the delete-worktree dialog now act on that host even when This PC has a repo or session of the same name.
- A remote session's sidebar row, Needs you row, notices and close dialog now act on that host when This PC has a session with the same id.
- An SSH connection that starts the background service now closes as soon as it ends, and `rustling-tulipd` output redirected to a file is no longer lost.

### Changed

- Settings now has OK, Apply and Cancel: your changes wait until you press OK or Apply, and Cancel or Esc discards them.

## v0.8.1-alpha

### Fixed

- A newly started Claude session no longer shows as Finished, or raises a Finished toast, before you have used it.

## v0.8.0-alpha

### Highlights

- The Dashboard shows every running agent at a glance and answers their questions and permission prompts with one click.
- On Windows, the app's own toasts answer a prompt or go to its pane without taking focus, with softer chimes.
- `rustling-tulipd` drives sessions from a shell: list, spawn, send, read, wait and watch.
- Sessions run as administrator are kept apart: programs without administrator rights can no longer start or reach them.

### Added

- The Dashboard opens on a Compact view: every running agent by repo, with its state, work and subagents, and no scrolling.
- Answer a session's question or permission prompt from the Dashboard with one click, or jump to its pane.
- Click a session in the Dashboard's By status view to open a drawer with its running summary, first prompt and recent work.
- Settings has a Dashboard page: turn session summaries on, pick the provider, store its key, set a daily cap and test it.
- On Windows, Settings › Notifications › Show toasts as can switch to the app's own toasts, which answer a prompt or go to its pane without taking focus.
- Finished toasts play the app's own sound instead of Windows', with their own chime, .wav or .ogg, or none, and stay silent during Do Not Disturb.
- Pick each toast's sound from a list of chimes in Settings › Notifications; the defaults are new, softer mallet chimes.
- Choose how long a Finished toast waits before it shows in Settings › Notifications, from none to 20 seconds.
- The Dashboard header shows today's cost, tokens and commits across every session, kept through daemon restarts.
- The Dashboard shows each session's last two hours as a bar with a short caption, beside its ten-minute activity.
- `rustling-tulipd` can drive sessions from a shell: `sessions`, `read`, `spawn`, `send`, `kill`, `wait` and `watch`, each with `--json`.
- The Dashboard's Issue column shows the Linear key named in a session's branch.

### Fixed

- Dragging the sidebar's edge no longer jumps it past the pointer; the edge now follows the mouse.
- A daemon running as administrator no longer lets programs without administrator rights start or reach its sessions; they are told to run as administrator.
- Sessions a remote client starts over SSH on a Windows host where you are signed in no longer run as administrator, and can use saved keys.
- A session started while no pane shows it, from a preset, auto-resume or another device, now starts instead of hanging.
- A running app checks for updates every hour instead of once a day, and Settings offers Restart to update as soon as a check finds one.

### Changed

- Session summaries stay off until you turn them on in Settings › Dashboard, since each one uses your provider's account; a saved choice is kept.
- A new window opens straight away when there is nothing to choose, instead of asking how to start with Start empty as the only option.
- Sessions started as administrator now keep their own settings, history, sessions and saved keys, separate from and starting without your usual ones, which stay where they are.

## v0.7.2-alpha

### Fixed

- A Finished toast no longer fires when a Stop hook sends the agent back to work; the session stays Working until its hooks finish.

## v0.7.1-alpha

### Fixed

- Finished toasts no longer fire after nearly every tool call while Claude works through a task-list item.
- A Finished toast now waits 5 seconds and is dropped if the session starts working again.

## v0.7.0-alpha

### Highlights

- Tail a log a chat command writes, in a scrolling box under its card that follows the file as it grows.
- Hear when an agent needs you, and on Windows see the Needs you count as a badge on the taskbar button.
- Start sessions faster: a Spawn submenu on every repo and workspace, a target dropdown, and a remembered Trusted choice.
- A quieter app: toasts and banners no longer narrate what you can already see.

### Added

- Right-clicking a repo or workspace offers a Spawn session submenu: Last, each agent, Shell and your presets.
- Opening a Bash or PowerShell card in the chat shows the whole command, one statement per line.
- The footer shows the app's version at its right end; hover it for the daemon's.
- A sound plays when an agent needs you: a bundled chime, your own .wav or .ogg, or none, set in Settings › Notifications.
- A chat command that writes a log offers Tail under its card: a scrolling box that follows the file as it grows.

### Fixed

- The app checks for updates as soon as it starts instead of 30 seconds later.
- The footer's status text shows only problems, not the focused session's name and id.
- Once Claude exits back to its shell, a session's Chat and Summary turn off and its pane shows the terminal, and they come back when Claude starts again.
- Text typed in a chat's message box survives a reconnect to its host.
- Chat question cards show the whole question, each answer's description and the question's header.
- Panes reopened after quitting with sessions kept running, or moved to another tab, draw at their new size at once instead of garbled until a key is pressed.
- An agent icon a remote host sends is drawn only when it is a plain, self-contained SVG; any other shows the generic glyph.

### Changed

- Sessions show their program as an icon (Claude, PowerShell, cmd, bash) in the sidebar, pane headers and spawn dialog, and Trusted as a shield.
- The New session dialog remembers your last Trusted launch choice.
- With Trusted launch by default on, the New session dialog skips its trusted warning and Launch last of a trusted session no longer asks for review.
- The New session dialog picks its repo or workspace from a dropdown instead of a wrapped list.
- Ctrl+click on a file in the terminal opens it in its default app and Ctrl+Shift+click in the viewer; the Settings switch for this is gone.
- Toasts and banners stop narrating what you can already see: no toast when an agent exits to its shell or a fetched page opens, and shorter spawn and launch notices.
- On Windows the Needs you count shows as a badge on the app's taskbar button instead of in the window title.

## v0.6.1-alpha

### Added

- A Frame width setting sets the coloured frame round the terminal from off to 6 px, for the app, a repo, a workspace or one session.

### Changed

- The coloured frame round a session's terminal is 1 px wide by default instead of 6 px, and the text keeps its place.

### Fixed

- A Claude session working on a task-list item no longer shows as idle mid-turn or sends a false Finished notification.

## v0.6.0-alpha

### Added

- Settings › Appearance opens a Themes window: pick a built-in or your own theme from a live preview with its contrast check.
- The Themes window's editor changes any colour of a copied theme, shows its contrast as you go, and can jump to a colour by clicking its preview.
- The Themes window exports a theme to the clipboard and a file, and imports a theme file as one of your own.
- A UI weight setting in Settings › Appearance draws the interface in Regular, Medium or SemiBold, applied at once.
- A terminal weight setting draws terminal text in Regular, Medium, SemiBold or Bold for the app, a repo, a workspace or one session, in place of the Bold checkbox.
- A UI text size setting in Settings › Appearance makes the interface's text 2 px smaller to 4 px larger, applied at once.
- `rustling-tulipd screen <session id>` prints how the app read a session's screen, rule by rule, with the screen itself, and `--fixture <path>` saves it.
- A Claude session's pane can show its conversation as a chat, with answers appearing as they are written, through the pane's Chat button, its menu or Ctrl+Shift+M; each session remembers which view it was last shown in.
- A chat pane shows what is still running under the chat: its subagents, background shells and the next wakeup, with their ages.
- A chat pane answers Claude's prompts from cards, by click or key, and sends your messages from a box under the chat, keeping your text when a send fails.
- A pane can show a session as a summary, one line per stretch of work that opens into its messages, through the header's Summary switch or Ctrl+Shift+U.
- Chat and summary panes draw stretchtext replies as expandable text: a click opens a short phrase into its longer form, one level at a time, and `‹` closes it.
- When Claude asks for you while a subagent's view is open in the terminal, the session switches back to the main conversation, setting any draft aside and restoring it afterwards.
- The app connects to this PC and every saved host you switch on at once, keeping each host's sessions, alerts and panels; the sidebar groups them by host, each with its own + Shell, remote panes and tabs name their host, and an offline host dims.
- Spawning, shells, Add repo, presets and Settings work on any connected host: the spawn picker groups repos by host and Settings has a host selector.

### Fixed

- Sessions running when you sign out, restart or shut down Windows are resumed automatically on the next start, instead of waiting in Recover.
- A session on a branch whose worktree folder you deleted by hand now starts, and Recreate from base works there, instead of failing with "already used by worktree".
- Deleting a locked worktree from Manage worktrees or a session discard now removes it completely, so its branch can be used again.
- After a restart, the app no longer mistakes another program that reused a session's process number for that session, so it can no longer stop or reattach the wrong one.
- A phone or laptop that drops off the tailnet without closing its connection is now disconnected within a minute, and a slow one no longer makes the host buffer every session's output without limit.
- Repos that store refs in git's reftable format now refresh their status and stash list after a commit, branch switch or stash.
- A long-running session's history now starts at a line when reopened, instead of mid colour code with stray characters at the top of the pane.
- A power cut or a sleep the PC never wakes from no longer leaves sessions, settings or saved hosts as empty or half-written files.
- Sessions no longer end when the terminal, IDE task or tool that started the app closes and takes its child processes with it.
- After a restart, or when Claude's hooks don't run, a session still running a background shell or subagent is no longer reported as finished.
- A worktrees folder that can't be created in Settings now shows why, such as "Access is denied".
- A session started just before the app's background service crashed or the PC restarted is no longer lost: it is recovered on the next start.
- An error that arrives while a repo's menu loads its presets now shows its own message, instead of marking the presets as failed to load.

### Changed

- The interface uses Inter by default, which reads better at small sizes; Geist is still in Settings › Appearance.
- The window and its terminals draw in the softer Nord colours by default, instead of the near-black look.
- The app-wide accent and terminal background now come from your theme; colours you set before become your theme "My colours".
- In Appearance, the first accent swatch is now "Theme" and the "Default" background follows the theme: picking either clears that level's colour.
- The Connections picker groups this PC, your saved hosts and the devices on your tailnet, shows each host's state, and adds a tailnet or SSH host from one form.
- Tab pills and the window title count the sessions that need you, showing nothing at zero; Settings › App title brings back busy/total or shows idle/total.

## v0.5.2-alpha

### Added

- The app checks for new releases, downloads and verifies them, and offers Restart to update; your sessions keep running through the update.

### Changed

- A higher-contrast look: menus, popovers and dialogs stand clearly above a near-black window, session rows are cards, and menu groups are ruled.

## v0.5.1-alpha

### Fixed

- A host's daemon started by an SSH connection no longer stops, taking its sessions with it, when that connection ends.
- A daemon started from an SSH login says it cannot reach Credential Manager, and how to start it so saved secrets work, instead of treating secrets and summarizer keys as missing.

## v0.5.0-alpha

### Added

- Connect to another Windows PC over SSH, without Tailscale: Add SSH host… in the Connections picker takes an alias or user@host, and Test connection checks it first.
- The installer puts its folder on your user PATH, and uninstall takes it off, so `rustling-tulipd` runs by name from a terminal or an SSH login.
- Open a repo's, workspace's or tab's menu from the keyboard with Shift+F10 or the Menu key, then pick a row with the arrows and Enter.
- Terminal programs that ask for urxvt or pixel-precise mouse reporting now get clicks, drags and the wheel in the format they asked for.
- A Dashboard button on the activity rail opens the Dashboard as a tab, one per window, with a count of sessions waiting on you.
- While the Dashboard is open, a working session's summary line refreshes every 3 minutes until its turn ends.
- Each finished turn of a Claude session is summarized in one line, kept across daemon restarts; a turn that ends asking you something lists the session under Needs you.
- A Finished notification is titled and worded from the turn's summary when one arrives within a few seconds, and a Needs you notification names the question or permission it waits on.
- The Dashboard tab lists every agent session by status: what each is doing now, its context, recent activity, cost and running subagents, with a queue of the sessions waiting on you.

### Fixed

- The Settings window keeps one size whichever category you pick, and scrolls a long one.
- A trusted Launch last again whose dialog cannot open, because another dialog is up, now says why instead of doing nothing.
- A repo or workspace menu disables Open in Explorer and Open in VS Code when the folder or workspace file is gone, and says so.
- The installer stops a running daemon only after it proves it is the real one, so the daemon's token never goes to another program listening on its port.
- Dropping a pane back where it already was no longer stops the tab arranging itself automatically.
- A watched VS Code workspace file edited while the daemon was down is applied when it starts.
- Looking for VS Code workspaces on a slow or offline folder no longer stalls typing and other actions until the search ends.
- A preset launch's progress toast no longer sticks at "Launching" when the app falls behind on updates.
- When a preset's script fails, the wizard marks the script that failed, and Esc no longer closes the wizard while its scripts are still running.
- A preset that sets its panes per tab to 0 is refused with an error naming the preset, instead of opening every session in its own tab.
- An agent that starts through a `.cmd` file refuses to launch, saying why, when a prompt, path or setting holds a character cmd would run or rewrite.
- A settings file that fails to load is kept beside a fresh one instead of being overwritten, and its saved secrets are not swept away.
- The daemon's and the app's logs no longer grow without limit while they run: each rolls over at 5 MiB.

## v0.4.0-alpha

### Added

- The Needs You panel says what a waiting session asks: its question, the tool it wants to run, or the plan to approve, cut short when it runs long.
- On a remote host the preset wizard takes typed paths on that host for its prompt file, prompt folder and path variables.
- Pop a pane, a whole tab, a diff or a session out into its own window; Dock back returns it to the main window.
- Pop-out windows reopen where you left them the next time the app starts.

### Fixed

- Before connecting, pairing, replacing or stopping the daemon, the app checks that the program on its port is really the daemon, so your key never reaches another program.
- A connection the daemon refuses always shows why, instead of sometimes dropping with no reason.
- A session brought back from Recover keeps its name, colours and place in the sidebar.
- Recovering a session in a shell never lets a `$`, `%`, `!` or backtick in your config folder's path run as shell code.
- A Worktrees folder the daemon can't create no longer leaves Settings showing it as saved after another window changes it.
- A text field you aren't typing in no longer shows its text selected, in Settings, the Spawn dialog and everywhere else.
- In Settings, when saving or applying makes the focused button go away, the keyboard moves to the next control instead of jumping back to the tabs.
- Arrow keys, Enter and Space no longer fold a repo row you can't see after switching to Source control or Needs You, or hiding the sidebar.
- A repo row's ▶ no longer stays lit after the pointer leaves the window or the sidebar is hidden and shown again.
- A session's last output before it ends always reaches its scrollback before it shows as stopped, and discarding a session right after stopping it leaves no folder behind.
- A preset launch's Stop all also stops sessions that haven't shown up in the sidebar yet, and cancels a running launch even before any session exists.
- A Claude session's name no longer flickers with Claude's spinner, and a session titled only "Claude Code" shows its own label instead.
- A Claude session started in your shell that is lost before its history is saved now comes back in Recover as Claude, with its settings and conversation, not as a plain shell.
- The "Spawning session…" notice goes away as soon as the session starts, or when the spawn is refused or cancelled, instead of lingering for several seconds.
- Clicking a button on the left-hand rail no longer leaves its tooltip covering the panel it just opened.
- On a remote host the Shell dialog takes a folder in the host's own path style, and a folder that isn't a full path on the host is refused instead of opening somewhere else.
- Approve… and Deny on a device-pairing notification now work when pressed from Action Center, even with the app closed, and notifications show as rustling-tulip instead of PowerShell.
- While a pairing request waits, "Have a code?" lets you type a code made with `rustling-tulipd pair` on the host.
- A setting the daemon refuses in Settings now shows as unsaved in its own field, instead of being blamed on another change or re-sent with every later click.

### Changed

- When remote access has no certificate, Settings says why: the certificate command failed, its files were unusable, Tailscale gave no name, or the certificate task stopped.

## v0.3.0-alpha

### Added

- Sort repos with the ones that need you on top (the default), by latest activity, or in your own order.
- An All / Active switch in the sidebar header shows only the repos and workspaces with live sessions.

### Fixed

- The window, the taskbar and Explorer show the app's own icon instead of the Windows default.

## v0.2.0-alpha

### Added

- Remote mode over Tailscale: open another PC's sessions from a host picker that lists your tailnet machines and reconnects to the last host at start.
- A new device connects only after you approve it on the host PC with a one-time pairing code.
- Settings > Remote access turns remote access on and lists the devices, with who is connected, when each was last seen, and Block and Forget.
- When a remote host's session count changed since your last visit, the app offers to keep your layout, open all its sessions or start empty.
- Add repo and Browse take a typed path on a remote host.
- Ctrl+click a file path in a remote session's terminal, or use Fetch file…, to copy the file to this PC and open it.
- A fetched HTML page brings the images and stylesheets it links with it.
- A built-in text viewer opens a Ctrl+clicked file path in a tab with line numbers and syntax colours, scrolled to the named line.
- Markdown files open rendered, with a Rendered / Source toggle, working links and `#heading` anchors.
- The viewer finds text with Ctrl+F, copies whole selected lines, and re-reads a changed file when you come back to its tab.
- A setting opens text files in VS Code or your default app instead of the viewer.
- Claude sessions a reboot or crash killed resume on their own at the next start, in their old panes with their names and colours.
- Sessions that could not resume wait in Recover sessions, ticked, with a notice saying how many came back.
- A Claude pane stays a working shell when Claude exits.
- Header buttons in a session pane jump up and down between the prompts you sent.
- Copying a selection across Claude Code's boxed panels leaves out the borders.
- Drag a pane or a sidebar session onto a pane or a tab pill to split, swap or move it, and drag to reorder the sidebar.
- Settings sets each agent's launch command: another program, an alias or extra arguments.
- Choose the interface font in Settings: Geist (the new default), Inter, Schibsted Grotesk or any installed font.
- Keep awake is a three-way switch: off, while a session is busy, or always.
- A Sessions under repos setting shows every session, only the busy ones, or a count.

### Fixed

- Only the client you are typing in sets a shared session's terminal size, and resizing the window or folding the sidebar claims it.
- Keys typed while the client is busy reach the shell in order.
- Remote sessions close when remote access is turned off or its port changes.

## v0.1.1-alpha

### Fixed

- Restart runs an exited session again in its own worktree instead of a new branch.
- A restarted session no longer hangs on a blank pane.
- A session you stopped shows as stopped, not as exit code 1 in Needs You.
- A reattached session shows its shell's name instead of `rt-tracer`.
- Recover sessions shows other recent sessions when nothing else is listed.
- Sessions no longer inherit a parent Claude Code session's environment variables.
- The client starts without a console window.
- The empty main area, the pane margins and the exited-session overlay draw on solid backgrounds.

## v0.1.0-alpha

The first alpha: a Windows desktop client and a long-lived daemon that run many Claude sessions in parallel across repos and multi-repo workspaces.

### Added

- Start a Claude session or a plain shell in a repo's folder, or in a new git worktree on its own branch.
- Group repos into a workspace, where one session works across all of them with their relative paths kept; a VS Code workspace file is offered as one.
- Sessions run under a supervisor process each, so closing the window or restarting the daemon never kills them.
- Each session's status comes from Claude Code's hooks and its screen: working, asking you something, finished, idle, or idle with background work running.
- The Needs You panel lists every session waiting on you, and Windows notifications say when a session needs you or finishes.
- Tabs and split panes, with drag to reorder tabs, move panes across tabs, rearrange a tab into a grid, and undo a closed tab.
- The sidebar groups sessions by repo or by tab; add and remove repos and workspaces, and launch a repo's last settings again.
- Presets start many sessions at once from a prompts file, a folder or GitHub issue ranges.
- Exclude a session from busy tracking.
- Run a Claude session on DeepSeek with your own `DEEPSEEK_API_KEY`.
- Secret environment values you give a session are stored in Windows Credential Manager, never in a settings file.
- The terminal draws combining characters, every text attribute and OSC 8 links, and opens file paths and URLs with Ctrl+click.
- Each worktree's changes, staging, commit, discard, stashes and history, with side-by-side word-level diffs.
- Settings has a page per agent, notification choices, and starts the daemon when you sign in.
- A per-user installer that stops a running daemon before it copies files, leaving sessions alive.
