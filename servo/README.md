# Ferrite with Servo

An experiment: Ferrite with pages drawn by [Servo](https://servo.org), a browser
engine written in Rust, instead of WebKit. Use the main Ferrite for everyday
browsing.

`../bundle-servo.sh` builds `Ferrite Servo.app`. You need
[rustup](https://rustup.rs), which picks the Rust version in `rust-toolchain.toml`.

![Wikipedia drawn by Servo](screenshot.png)

## What works

Tabs, saved tabs, bookmarks, history, suggestions, Google search, zoom, dark
mode, dropdowns, right-click menus, page dialogs, file pickers and pop-up
blocking. The self-test covers most of these on a small local site, then opens
Wikipedia and Google. File pickers and saved tabs are not in it.

`src/main.rs` turns on Servo features that are off by default, because many sites
need them. `src/sitefixes.js` and `src/sitefixes.css` work around Servo problems on
pages: pale text on white in dark mode, icons that lose their colour, Google's
results sitting under its sidebar, and YouTube's results staying hidden.

## What doesn't

- **No video or audio.** This build has no media support, and Servo lacks the
  streaming feature (Media Source Extensions) that YouTube uses. That is
  [being worked on](https://github.com/servo/servo/issues/22416)
- No downloads, private windows, find on page or colour pickers
- It can't be the default browser, and pages can't use the camera or microphone
- Some sites look wrong. On Wikipedia some icons are solid squares, and icons are
  missing on YouTube
- **Pages are not sandboxed.** They run inside the app's own process, so a hole in
  Servo could expose your files. WebKit and Chrome isolate pages
- Security fixes only arrive when you update the `servo` version and rebuild
- The app is about 130 MB and used about 490 MB of memory with two tabs open

Not tested yet: signing in, and heavy web apps.

## Code

| File | What it does |
| --- | --- |
| `src/main.rs` | Shared state, Servo's settings and the event loop |
| `src/browser.rs` | One tab: window, page, input and what the page may do |
| `src/bar.rs` | The toolbar, suggestions and pop-up menus |
| `src/menus.rs` | The menu bar |
| `src/dialogs.rs` | Page dialogs, file picker and clearing data |
| `src/keys.rs` | Keyboard events |
| `src/selftest.rs` | Drives the real window, left out of normal builds |

Address rules, storage, built-in pages and toolbar pieces come from `../src`.
This folder is its own Cargo project, so the WebKit version still builds with
older Rust.

Servo does not accept AI-generated contributions, and this code was written with
AI. Read [its policy](https://book.servo.org/policy/ai-usage.html) before sending
any of it there.
