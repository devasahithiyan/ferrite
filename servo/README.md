# Ferrite with Servo

An experiment: Ferrite's toolbar and start page, with pages drawn by
[Servo](https://servo.org), a browser engine written in Rust, instead of WebKit.
Use the main Ferrite for everyday browsing.

![Wikipedia drawn by Servo](screenshot.png)

## Build and run

You need macOS 14 or later, Xcode or its command line tools, and
[rustup](https://rustup.rs), which picks the Rust version in
`rust-toolchain.toml` (1.99.1).

```sh
./bundle.sh
open "Ferrite Servo.app"
```

The first build compiles all of Servo. On an 8 GB Apple silicon Mac it took
more than ten minutes and several GB of disk space. Later builds took about 8 seconds.

## What works

One window with an address bar, Google search, back, forward, reload, page
titles, load progress and dark mode. The self-test checks these, and that a
click and a key press reach the page.

## What doesn't

- No tabs, bookmarks, history, downloads, private windows or find on page
- No page dialogs, `<select>` menus or file pickers, and links that open a new
  window do nothing
- Some sites look wrong. On Wikipedia some icons are solid squares, and Google's
  results were cut off on the left
- The app is about 130 MB, against under 1 MB for the WebKit version. It used
  around 430 MB of memory during the self-test
- Security fixes for Servo only arrive when you update the `servo` version and
  rebuild. WebKit is updated with macOS

Not tested yet: scrolling, resizing, copy and paste in pages, signing in, video.

## Code

| File | What it does |
| --- | --- |
| `src/main.rs` | The window, Servo and the events between them |
| `src/bar.rs` | The native toolbar and menus |
| `src/keys.rs` | Keyboard events |
| `src/selftest.rs` | `FERRITE_SHOTS=folder cargo run --release --features selftest` |

The address bar, address rules and start page come from `../src`. This folder is
its own Cargo project, so the main browser still builds with older Rust.

Servo does not accept AI-generated contributions, and this code was written with
AI. Read [its policy](https://book.servo.org/policy/ai-usage.html) before sending
any of it there.
