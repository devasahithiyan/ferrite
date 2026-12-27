# Ferrite and Chrome

Ferrite is a small browser built on a young engine. Chrome does far more, and is
the safer choice for banking, work accounts and anything important.

Ferrite comes in two versions. The default draws pages with Servo. The other uses
WebKit, the engine behind Safari.

## The main difference: the engine

Chrome ships its own engine, Blink, with the V8 JavaScript engine. Servo is
written in Rust and still unfinished. So:

- Some sites look wrong or don't work in Ferrite. The WebKit version handles more.
- Servo's security fixes need a rebuild. WebKit's arrive with macOS updates, and
  Chrome updates itself.
- Ferrite works on macOS only.

## Side by side

| | Ferrite | Ferrite WebKit | Chrome |
| --- | --- | --- | --- |
| Engine | Servo, included | WebKit, from macOS | Blink and V8, included |
| Size on the Mac it was built on | about 130 MB | about 0.7 MB | about 1.5 GB |
| Own code | about 5,100 lines of Rust for both | | millions of lines, mostly C++ |
| Platforms | macOS 14 or later | macOS 14 or later | macOS, Windows, Linux, ChromeOS, Android, iOS |
| Updates | rebuild it yourself | app: rebuild, engine: with macOS | automatic |
| Tabs, bookmarks, history, zoom | yes | yes | yes |
| Video and audio | no | yes | yes |
| Find on page | no | yes | yes |
| Private windows | no | yes | yes |
| Downloads | no | saves files, no list or pause | full manager |
| Restore tabs | always | always | optional |
| Tab groups, pinned tabs, tab search | no | no | yes |
| Address bar suggestions | from bookmarks and history | from bookmarks and history | also from the web |
| Default search | Google, changed in code | Google, changed in code | Google, changed in settings |
| Extensions | no | no | yes |
| Saved passwords and autofill | no | no | yes |
| Passkeys | no | no, needs permission from Apple | yes |
| Sync between devices | no | no | yes, with a Google account |
| Profiles | no | no | yes |
| Translation | no | no | yes |
| Printing | no | no | yes |
| Settings page | no | no | yes |
| Developer tools | no | WebKit's Web Inspector | Chrome DevTools |
| WebUSB, Web Bluetooth, Web Serial | no | no | yes |
| Username and password pop-ups (HTTP authentication) | no | no | yes |
| Usage reports | none sent by Ferrite | none sent by Ferrite | optional, sent to Google |

The WebKit version is small because its engine is already part of macOS.

## Security

Default Ferrite runs pages inside its own process, without a sandbox, so a hole in
Servo could expose your files. The WebKit version gets WebKit's separate,
sandboxed page processes. Both block unrequested pop-ups and show when a
connection isn't encrypted.

Chrome adds a dedicated security team, frequent updates, Safe Browsing warnings,
download scanning and per-site permission settings. Ferrite has had no security
review.

## Not tested in Ferrite

- Signing in with Google by password, which can refuse browsers it doesn't recognise
- Protected video such as Netflix
- Video calls
- Speed and memory use compared with Chrome
