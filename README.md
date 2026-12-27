# Ferrite

A small web browser for macOS, written in Rust. [Servo](https://servo.org),
a browser engine also written in Rust, draws the pages.

![Ferrite showing a Wikipedia article](docs/screenshot.png)

![The start page, with iron filings lined up around a magnet](docs/start-page.png)

See [how it compares with Chrome](docs/chrome-comparison.md) and
[how the code works](docs/architecture.md).

**Servo is young.** Some sites look wrong or don't work, and pages are not
sandboxed. Use another browser for banking and important accounts. A
[WebKit version](#the-webkit-version) is included too.

## Build and run

You need macOS 14 or later, Xcode or its command line tools, and
[rustup](https://rustup.rs), which picks the right Rust version for Servo.

```sh
./bundle.sh          # builds Ferrite.app
open Ferrite.app
```

The first build compiles all of Servo. On an 8 GB Apple silicon Mac it took more
than ten minutes and about 5 GB of disk space. Later builds take seconds.

To install it, drag `Ferrite.app` into Applications. It is signed for local use
only, so a copy sent to another Mac will be blocked by Gatekeeper. Build it on
that Mac instead.

### The WebKit version

`./bundle-webkit.sh` builds `Ferrite WebKit.app`, which uses the engine built
into macOS. It builds quickly with Rust 1.73 or later, is under 1 MB, works with
more sites, and adds downloads, private windows, find on page and WebKit's Web
Inspector. Both versions share history and bookmarks.

## Features

- Tabs, including reopening closed tabs and restoring tabs at the next start
- One bar for addresses and searches (Google), with suggestions from your
  bookmarks and history
- Dark by default, websites included. **View > Dark Mode** switches it off
- Bookmarks and history, with pages you can filter
- Page zoom and full screen
- Pop-ups blocked unless you clicked something

Missing for now: video and audio, downloads, private windows, find on page and colour pickers.
See [what doesn't work with Servo](servo/README.md#what-doesnt).

## Shortcuts

| Keys | Action |
| --- | --- |
| ⌘T, ⌘W, ⇧⌘T | New tab, close tab, reopen closed tab |
| ⌘N | New window |
| ⌘L | Go to the address bar |
| ↑, ↓, Return | Choose a suggestion |
| ⌘1 to ⌘8, ⌘9 | Go to that tab, go to the last tab |
| ⌘[, ⌘] | Back, forward |
| ⌘R | Reload |
| ⌘+, ⌘-, ⌘0 | Zoom in, zoom out, actual size |
| ⌘D, ⇧⌘B | Bookmark this page, show bookmarks |
| ⌘Y, ⇧⌘H | Show history, home page |
| ⌘-click | Open a link in a background tab |

## Your data

History, bookmarks and open tabs are plain text files in
`~/Library/Application Support/Ferrite`. They are not encrypted and never leave
your Mac. Cookies are in its `Servo` folder, also unencrypted. **Ferrite > Clear
Browsing Data** deletes history, cookies and caches, and keeps bookmarks.

Set `FERRITE_DATA_DIR` to keep the text files somewhere else.

To use another search engine, change `SEARCH` and `SEARCH_NAME` in
`src/address.rs` and rebuild.

## Tests

```sh
cargo test    # logic
(cd servo && FERRITE_DATA_DIR=/tmp/ferrite cargo run --release --features selftest)
```

The second one opens the browser, uses it for about 40 seconds, prints a result
for each step and quits. Its last steps need an internet connection. To test the
WebKit version, run `FERRITE_DATA_DIR=/tmp/webkit cargo run --features selftest`
in the main folder.

## License

[MIT](LICENSE)
