# Account sign-in in its own browser profile

Each saved Claude account signs in through a browser profile that Rustling Tulip keeps for it, so Log in again opens a window already signed in to that account. Asked for by the owner as a hotfix, limited to this: no Firefox containers, no embedded browser, no button that renews several accounts at once.

## What was measured

- `claude auth login` 2.1.358 on Windows runs the program the `BROWSER` variable names with one argument, the full sign-in address with its `localhost` callback, and `--email` adds the address to it as `login_hint`.
- The login ends 30 days after sign-in and use does not extend it ([Claude Code authentication](https://code.claude.com/docs/en/authentication)). A claude.ai browser session ends after 28 days without use, and any use starts the 28 days again ([Claude help](https://support.claude.com/en/articles/10310342-how-do-i-log-out-of-all-active-sessions)). So an account is renewed before day 28, or its profile is signed out too.

## Decisions

All are the orchestrator's, open to the owner.

1. **The daemon opens the browser, never the login's process tree.** The login runs in a tracer's job, which can end the browser before it saves its cookies. The CLI's `BROWSER` is the tracer executable, which only writes the address to a file in the run's scratch folder; the daemon reads it and starts the browser.
2. **One profile folder per account**, `<data dir>/sign-in-browsers/<profile id>/`, with `profiles.json` beside them mapping an account number to its profile id and browser. A profile is mapped once its login's capture names the account, also when the store kept the copy it had, since the browser is signed in to that account either way.
3. **The browser** is the default one on Windows when it is Firefox or Chromium-based, else Edge; on macOS the first installed of Chrome, Edge, Brave and Firefox. With none, the login works as it did before.
4. **Log in again names its account**, so the email is filled in and a sign-in that comes back as another account is refused, not saved, and its profile forgotten.
5. **Log in a new account…** gets a new profile, which becomes the new account's.
6. **The account in use is not renewed in place**: its stored copy belongs to the live login. The app says to switch first, where it used to report success and save nothing.
7. **Renewal is offered from 7 days before the sign-in ends**, inside the 28 days, with the end date on the row.

## Steps

- [x] Sign in through the account's own browser profile (tracer, daemon, plugin, protocol, the button's message)
- [ ] Show when a sign-in ends and offer Log in again a week early
