# Ferrite

A small web browser for macOS, written in Rust. WebKit, the engine built into
macOS, draws the pages. The window, tabs, address bar, history, bookmarks and
downloads are Rust.

![Ferrite showing a Wikipedia article](docs/screenshot.png)

![The start page, with iron filings lined up around a magnet](docs/start-page.png)

See [how it compares with Chrome](docs/chrome-comparison.md) and
[how the code works](docs/architecture.md). An experimental
[Servo version](servo/README.md) draws pages with a Rust engine instead.

## Build and run

You need macOS 14 or later, Xcode or its command line tools, and Rust through
rustup, which fetches the version in `rust-toolchain.toml`.

```sh
./bundle.sh          # builds Ferrite.app
open Ferrite.app
```

To install it, drag `Ferrite.app` into Applications. It is signed for local use
only, so a copy sent to another Mac will be blocked by Gatekeeper. Build it on
that Mac instead.

`cargo run -- example.com` runs it without packaging.

### The Servo version

`./bundle-servo.sh` builds `Ferrite Servo.app`, which draws pages with
[Servo](https://servo.org), a browser engine written in Rust. It's for trying
out, not everyday browsing: it can't play video, some sites look wrong, and pages
aren't sandboxed. [Read more](servo/README.md) before building it. The first
build takes more than ten minutes and about 5 GB. Both versions share history
and bookmarks.

## Features

- Tabs, including reopening closed tabs and restoring tabs at the next start,
  even after a crash
- Ads and trackers blocked with EasyList and EasyPrivacy, with a switch for each site
- One bar for addresses and searches (Google, DuckDuckGo, Bing or Brave), with suggestions from your
  bookmarks and history
- Dark by default, websites included. **View > Dark Mode** switches it off
- Saved passwords, kept in your Mac's Keychain
- Bookmarks and history, with pages you can filter
- Private windows, with separate cookies and no history
- Downloads, with a list that shows progress and lets you cancel, open or find a
  file. Nothing is overwritten
- Pages that crash reload themselves once
- Printing, and saving a page as a PDF
- Bookmarks and passwords brought over from other browsers
- A settings page, and a notice when a newer version is on GitHub
- Find on page, page zoom, full screen, swipe to go back
- Pop-ups blocked unless you clicked something
- WebKit's Web Inspector, from the right-click menu

## Shortcuts

| Keys | Action |
| --- | --- |
| ⌘T, ⌘W, ⇧⌘T | New tab, close tab, reopen closed tab |
| ⌘N, ⇧⌘N | New window, new private window |
| ⌘L | Go to the address bar |
| ↑, ↓, Return | Choose a suggestion |
| ⌘1 to ⌘8, ⌘9 | Go to that tab, go to the last tab |
| ⌘[, ⌘] | Back, forward |
| ⌘R | Reload |
| ⌘F, ⌘G, ⇧⌘G | Find, next match, previous match |
| ⌘+, ⌘-, ⌘0 | Zoom in, zoom out, actual size |
| ⌘D, ⇧⌘B | Bookmark this page, show bookmarks |
| ⌘Y, ⇧⌘H | Show history, home page (Google unless you change it in Settings) |
| ⇧⌘J | Show downloads |
| ⌘P | Print, or save as a PDF |
| ⌘, | Settings |
| ⌘-click | Open a link in a background tab |

## Ad blocking

Ferrite blocks ads and trackers with [EasyList and EasyPrivacy](https://easylist.to),
about 142,000 rules, and hides most of the empty boxes ads leave. It's on from the
start. **View > Block Ads** turns it off everywhere. If a site misbehaves, use
**View > Allow Ads on This Site**.

Ferrite downloads the lists from easylist.to at its first start and then once a
day while blocking is on. That shows the site your internet address, but nothing
about the pages you visit. Settings shows when they were last checked. Until the
first download is ready, a short list in `src/blocklist.txt` is used.

On YouTube, most videos start without an ad. YouTube's servers insist on some, and
hold the video back if they're removed, so Ferrite covers and mutes those and ends
them as soon as YouTube lets you skip. You may see "Skipping an ad…" for 5 to 20
seconds. YouTube changes often, so this may stop working.

The lists aren't part of this repository. Their authors license them under GPL 3
or later and CC BY-SA 3.0. [adblock-rust](https://github.com/brave/adblock-rust),
by Brave under MPL 2.0, turns them into rules, and WebKit does the blocking.

## Saved passwords

After you sign in to a site, Ferrite offers to save the password. When you next
click in an empty sign-in field there, it offers to fill it in. Nothing is filled
in until you agree, and only on the exact host it was saved for, over an encrypted
connection. Private windows never offer to save.

**⋯ > Passwords** lists them, and lets you copy or delete one. Copying asks for
Touch ID or your Mac's password.

They're ordinary Keychain entries named "Ferrite", so other software you allow
can read them too. Ferrite is signed for local use only, so after each rebuild
macOS asks before giving it a password it saved earlier. Choose **Always Allow**.

## Moving from another browser

Open **Settings** (⌘,) and look under **Bring over from another browser**.

- **Bookmarks:** export them from the other browser as an HTML file and choose it.
  If Chrome is on this Mac, **From Chrome** reads its main profile directly.
- **Passwords:** export them as a CSV file and choose it. A password Ferrite
  already has is never replaced. The file is readable by anyone who opens it, so
  Ferrite then offers to move it to the Trash.

## Updates

Once a day Ferrite reads the version number in this repository's `Cargo.toml` and
tells you if it's newer than yours. It sends nothing about you and installs
nothing: pull, run `./bundle.sh` and replace the app. Settings turns this off.
To announce a version, raise it in `Cargo.toml` and `macos/Info.plist`.

## Your data

History, bookmarks, the downloads list, settings and open tabs are plain text files in
`~/Library/Application Support/Ferrite`. They are not encrypted and never leave
your Mac. Passwords are never in them, but `never-save.tsv` lists sites you chose
not to save one for. WebKit stores cookies and caches separately. **Ferrite > Clear
Browsing Data** deletes history, cookies and
caches, empties the downloads list, and keeps bookmarks, passwords and
downloaded files.

Set `FERRITE_DATA_DIR` to keep the text files somewhere else.

To add a search engine, add it to `ENGINES` in `src/address.rs` and rebuild.

## Tests

```sh
cargo test                                                   # logic
FERRITE_DATA_DIR=/tmp/ferrite cargo run --features selftest  # the real window
```

The second one opens the browser, uses it for about a minute and a half, prints a
result for each step and quits. Its last step needs an internet connection.
To halve the time, run it twice at once, with `FERRITE_PART=passwords` and
`FERRITE_PART=rest`, each with its own folder. It uses its own Keychain entries
and deletes them afterwards.

## License

[MIT](LICENSE)
