# Ferrite and Chrome

This page is about the main, WebKit version. The [Servo version](../servo/README.md)
does much less.

Ferrite covers everyday browsing in a very small app. Chrome does far more, and
is the safer choice for banking, work accounts and anything important.

## The main difference: the engine

Chrome ships its own engine, Blink, with the V8 JavaScript engine. Ferrite uses
WebKit, which comes with macOS and also powers Safari. So:

- Pages look and behave much as they do in Safari, not as in Chrome.
- Sites that only support Chrome may misbehave.
- Engine security fixes arrive with macOS updates. Chrome updates itself.
- Ferrite works on macOS only.

## Side by side

| | Ferrite | Chrome |
| --- | --- | --- |
| Engine | WebKit, from macOS | Blink and V8, included |
| Size on the Mac it was built on | about 3.5 MB | about 1.5 GB |
| Own code | about 5,900 lines of Rust | millions of lines, mostly C++ |
| Platforms | macOS 14 or later | macOS, Windows, Linux, ChromeOS, Android, iOS |
| Updates | tells you, then rebuild it yourself | automatic |
| Tabs, bookmarks, history, find, zoom | yes | yes |
| Private windows | yes | yes |
| Downloads | list with progress and cancel, no pause | full manager |
| Ad blocking | built in, with EasyList and EasyPrivacy | needs an extension |
| Restore tabs | always | optional |
| Tab groups, pinned tabs, tab search | no | yes |
| Address bar suggestions | from bookmarks and history | also from the web |
| Default search | Google, or three others | Google, or others |
| Extensions | no | yes |
| Saved passwords | in the Mac's Keychain | in Chrome or a Google account |
| Addresses and cards filled in | no | yes |
| Passkeys | no, needs permission from Apple | yes |
| Sync between devices | no | yes, with a Google account |
| Profiles | no | yes |
| Translation | no | yes |
| Printing and PDFs | yes | yes |
| Import from other browsers | bookmarks and passwords, from files | yes |
| Settings page | a short one | yes |
| Developer tools | WebKit's Web Inspector | Chrome DevTools |
| WebUSB, Web Bluetooth, Web Serial | no | yes |
| Username and password pop-ups (HTTP authentication) | no | yes |
| Usage reports | none, only daily checks for a new version and ad lists | optional, sent to Google |

The sizes aren't like for like: Ferrite is small because the engine is already
part of macOS.

## Speed and memory

Measured on 27 December 2026 with Ferrite 0.2.1 and Chrome 159 on a Mac with
8 GB of memory. Chrome used an empty profile. Memory is what Activity Monitor
shows, for the app and everything it starts.

| | Ferrite | Chrome |
| --- | --- | --- |
| Opening the app until a small page is drawn, middle of 10 runs | 593 ms | 582 ms |
| Memory with one Wikipedia article, middle of 3 runs | 209 MB | 371 MB |
| Memory with ten websites loaded, average of 2 runs | 1,325 MB | 1,800 MB |
| Processor time to load those ten, average of 2 runs | 25.6 s | 24.8 s |

So Ferrite uses less memory, and is about level on opening and loading. Part of
the difference is that it blocks ads. Memory for ten websites varies a good deal
from run to run. These figures are from before
the larger ad lists in 0.3.0, which cut the memory for one ad-heavy news site by
about 30%. How fast a website itself runs is up to WebKit, not Ferrite.

## Security

Ferrite benefits from WebKit's separate, sandboxed page processes. It also
blocks unrequested pop-ups, marks downloads for macOS to check, and shows when a
connection isn't encrypted.

Chrome adds a dedicated security team, frequent updates, Safe Browsing warnings,
download scanning and per-site permission settings. Ferrite has had no security
review.

## Not tested in Ferrite

- Signing in with Google by password, which can refuse browsers it doesn't recognise
- Protected video such as Netflix
- Video calls
- Scrolling, and how fast heavy pages run, compared with Chrome
