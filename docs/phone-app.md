# The phone app

The phone app is the native iPhone app that shows your PC's sessions: Home with its Needs you tray, a session's chat and live terminal, a New session page, and push notifications when a session wants you. It is the desktop client's Rust in a phone layout, one more client of your PC's daemon over your tailnet; the old web app that the PC used to serve is gone, and a browser opening the PC's address gets nothing.

## What you need

- The phone app on an iPhone, installed from TestFlight.
- Tailscale on the iPhone, signed in as the same Tailscale user as the PC. The phone has to be on the tailnet to connect to the PC; a push reaches it without the tailnet.
- HTTPS certificates turned on for the tailnet in the Tailscale admin console (DNS page).
- Remote access turned on on the PC.

## Turn on Remote access on the PC

Open Settings → Remote access on the PC and turn on the switch `Allow remote access over Tailscale`. When the line reads `Serving on your tailnet.`, the section shows the PC's address, `https://<host>:8787`, where `<host>` is the PC's MagicDNS name. The port is 8787 unless you changed it in the `Port` field. The phone needs the name and the port, not a page to open.

If the line says something else, such as `Tailscale is not running. Start it and remote access connects on its own.`, fix that first; [remote-hand-checklist.md](remote-hand-checklist.md) section 1 lists each message.

## Add the PC

With no host saved, the phone opens on the `Add a host` form. Type the PC's MagicDNS name and port, then save: the phone connects and the host's row says `Connecting…`. Settings → Hosts adds more hosts later, and the same page holds the phone's own SSH key for a PC reached over SSH instead of the tailnet.

## Pair

A host the phone has no token for shows `Not paired` and a `Pair` button on its row. Tap it to open the pairing dialog, `Pair with <host>`. Either of these finishes it.

**Approve on the PC.** Tap `Ask to pair`. On the PC, a Windows toast `A device asks for remote access` appears, and Settings → Remote access shows the phone under Waiting devices. Press `Approve…` on the toast, then `Approve` in the dialog. The PC shows a six-digit code; type it into the phone's code field and tap `Pair`. The phone has no camera scanner, so the code is always typed.

**Mint a code on the PC.** On the PC, run `rustling-tulipd pair` (the daemon has to be running). It prints `Pairing code: <six digits>`. Type those six digits into the phone's code field and tap `Pair`. No approval on the PC is needed, and the code works once, for one device within the minutes it names.

The phone keeps its token in the iOS Keychain, so it stays paired across relaunches. If the PC turns the request down, the dialog offers `Ask to pair` again.

## Home and sessions

Home lists each host's sessions grouped by repo or workspace; a group holding sessions that need you wears an amber mark. Rows stay where they are when a status changes. `Sort` orders them (Manual, A–Z or Desktop tabs) with a `Needs you first` switch, and a long press on a row opens a sheet with Stop and Resume. The Needs you tray above the list shows one card at a time; yes/no and permission prompts are answered from it, and `Open` opens the session.

A session opens on its chat, with the live terminal behind a Terminal toggle in its header. A prompt rises as a bottom sheet over the chat with its answer buttons. The composer has `Attach` (photos, files and the camera), `Quick` (your saved replies) and `Keys` (the terminal's key grid); edit them in Settings → Replies and Settings → Keys. `New` on Home opens the `New session` page: pick a target (a repo or workspace on any connected host), a runtime, a branch and optional advanced settings, then `Spawn`.

The phone has no Launch last and no presets; start a session from `New`, or from the desktop.

Files and links shared from other apps through the iOS Share sheet (`Rustling Tulip Share`) land in a sheet where you pick the session that gets them.

## Notifications

Settings → Notifications has one switch per saved tailnet host whose daemon offers push. Turning it on asks iOS for permission the first time, registers the phone with that host, and makes the phone's push keys in the Keychain; turning it off makes the PC forget the phone. A PC reached only over SSH sends no push; add it as a tailnet host too.

A registered phone gets a push when a session starts waiting on you (Needs you) and when a session's turn ends (Finished). The pushes go through the project's push relay to Apple, encrypted from the PC to the phone, and the app's notification extension decrypts them; the relay never sees their text. The `Finished alerts wait` row on the same page sets how long a Finished push waits (`None`, `2 s`, `5 s`, `10 s` or `20 s`), since an agent often starts again at once.

The pushes wait while you are at your computer: you are at the desk when a desktop window of the app is focused and the PC has had keyboard or mouse input in the last 3 minutes. A held Needs you push arrives when you walk away, if the session still needs you; a held Finished push is dropped.

The app's icon badge counts the sessions that need you, and a notification's tap opens its session. The page shows `Notifications are blocked for this app. Turn them on in Settings, then come back.` when iOS permission is denied.

## When something is off

**A host reads Offline or Reconnecting….** The phone redials every saved host when it comes back to the foreground, and a host's `Retry` redials at once. Check that Tailscale is on in the iPhone and signed in as the PC's Tailscale user, that Remote access is on and reads `Serving on your tailnet.` on the PC, and that the saved name and port match Settings → Remote access.

**The phone asks to pair again.** The PC refuses a phone it has blocked or forgotten. Settings → Remote access on the PC lists the phone under `Devices`: when it shows `Blocked`, press `Forget`; when it is not listed, there is nothing to forget. Then tap `Pair` and pair again as above.

**No pushes.**

- Check the host's Notifications switch in Settings → Notifications and iOS's own notification setting for the app.
- A PC window in use holds the pushes until you walk away.
- The PC needs outbound HTTPS to the push relay.

By-hand checks of all of this on a real iPhone are in [remote-hand-checklist.md](remote-hand-checklist.md) sections 13 and 14. The app's design is in [plans/mobile-app.md](plans/mobile-app.md) and [native-client.md](native-client.md) "Phone shape".
