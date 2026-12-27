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
| Size on the Mac it was built on | about 0.9 MB | about 1.5 GB |
| Own code | about 5,400 lines of Rust | millions of lines, mostly C++ |
| Platforms | macOS 14 or later | macOS, Windows, Linux, ChromeOS, Android, iOS |
| Updates | tells you, then rebuild it yourself | automatic |
| Tabs, bookmarks, history, find, zoom | yes | yes |
| Private windows | yes | yes |
| Downloads | list with progress and cancel, no pause | full manager |
| Ad blocking | built in, short list | needs an extension |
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
| Usage reports | none, only a daily version check | optional, sent to Google |

The sizes aren't like for like: Ferrite is small because the engine is already
part of macOS.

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
- Speed and memory use compared with Chrome
