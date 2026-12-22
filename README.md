# oci-cockpit

A small personal macOS app around the official Claude Code: pick a ticket, press **Start**, work with Claude in a real terminal, move the ticket on. Tauri 2, Rust, plain HTML/CSS/JS, xterm.js.

It is built for one person and one project: the repository, dev container, board and status names are constants in `src-tauri/src/tickets.rs` and `src-tauri/src/env.rs`.

## What the list shows

Your tickets in "To check KO", "In progress" and "Todo", every ticket in "Pair review" (yours are marked), and the unassigned ones in "Anybody can take" (closed at first). Type a number to open any other ticket.

## What Start does

1. Starts the dev container if it is off.
2. Assigns the ticket to you if it is in "Anybody can take".
3. Finds the ticket's branch, or creates it linked to the issue (your own tickets only), then switches and pulls.
4. Starts the application, or restarts it if the branch changed.
5. Moves your ticket to "In progress", only from "Todo", "To check KO" or "Anybody can take".
6. Opens Claude Code with a prompt about the ticket.

The button says what it will change on GitHub. It stops and asks before any change when there is uncommitted work, when Claude is working on another ticket, or when several branches match. It never stashes, commits, resets or deletes anything.

## Needs

macOS, Docker, and `gh` (signed in, with the `project` scope), `tmux` and `claude` on the PATH of your login shell.

## Build

Rust, Node, then:

```sh
npm install
npm run build
cp -R src-tauri/target/release/bundle/macos/Cockpit.app ~/Applications/
```

`npm run dev` runs it from source. The app is not signed: it only opens without a warning on the Mac that built it.

## Good to know

- Claude runs in the home folder and asks "Trust this folder?" each time. Choose **Yes** in the terminal; "No" closes the session, and Start opens it again.
- macOS asks once whether Cockpit may read Documents, Desktop or Downloads, the first time Claude looks there. Until you answer, that Claude session stays blank or frozen. A rebuilt app asks again.
- Closing the window leaves Claude running. To reach a session from any terminal: `tmux -L cockpit attach -t '=owork-<number>'`.
- After a restart of the Mac, **Resume** continues the last conversation of a ticket.
- To select text, drag: it is copied when you release. Hold Option to select across tmux.
- The prompts are in `~/Library/Application Support/local.cockpit.owork/config.toml`. Restart the app after a change.
- All tickets share one code folder, one database and one running application: one branch at a time.
- A branch that changes Odoo fields may still need Odoo restarted and its module upgraded by hand.

## Tests

```sh
cargo test --manifest-path src-tauri/Cargo.toml   # no GitHub, Docker or tmux
npm run test:ui                                   # the real page in a hidden Chrome
```

`src-tauri/tests/live.rs` holds checks against the real services, run by hand.
