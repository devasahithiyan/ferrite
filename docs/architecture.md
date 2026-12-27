# How Ferrite works

There are two apps in this repository. This page describes the main one,
which draws pages with WebKit. The experimental Servo version has
[its own page](../servo/README.md#code) and shares `ui.rs`, `address.rs`, `store.rs`
and `pages.rs` with it.

Ferrite calls Apple's AppKit and WebKit directly through the `objc2` crates.
There is no JavaScript interface layer and no cross-platform toolkit.

| File | Contents |
| --- | --- |
| `src/app.rs` | Menus, shared state, starting and quitting |
| `src/browser.rs` | One tab: toolbar, page, dialogs |
| `src/downloads.rs` | Saving files, and the downloads page |
| `src/passwords.rs` | Offering to save and fill in passwords, and the passwords page. `passwords.js` watches the forms |
| `src/settings.rs` | Your choices, and the settings page |
| `src/import.rs` | Reads bookmarks and passwords from other browsers |
| `src/updates.rs` | Checks GitHub for a newer version |
| `src/keychain.rs` | Reads and writes the Keychain |
| `src/blocker.rs` | Gives each tab its ad-blocking rules, or the short ones in `blocklist.txt` |
| `src/ui.rs` | The toolbar pieces, floating panels and animations |
| `src/address.rs` | Decides whether typed text is an address or a search |
| `src/lists.rs` | Downloads the public ad lists and turns them into rules for WebKit |
| `src/store.rs` | History, bookmarks and the saved session |
| `src/pages.rs` | HTML for the home, history, bookmarks and error pages, with `pages.css`, `filter.js` and `filings.js` |
| `src/scheme.rs` | Serves those pages to WebKit as `ferrite://` addresses |
| `src/selftest.rs` | Test that drives the real window, left out of normal builds |

## Tabs

Each tab is a complete window with its own toolbar and web view. macOS groups
the windows and draws the tab bar. A `Browser` object owns the window and is the
delegate for everything in it. `app.rs` keeps the list of open tabs, and a tab
removes itself from the list when its window closes.

## Loading a page

1. `address::resolve` turns the typed text into a URL.
2. WebKit asks `Browser::policy` about each navigation. It allows the load,
   turns it into a download, opens a background tab for a ⌘-click, or hands
   links such as `mailto:` to macOS.
3. WebKit reports changes to the title, address and progress, and
   `Browser::sync` updates the toolbar to match.
4. When the page finishes, the visit is added to history. The title can arrive
   slightly later, so it is updated separately.

## Look and motion

Ferrite is a magnetic ceramic, so the start page is a field of iron filings that
lines up with the pointer. It stops drawing when nothing moves. The colours are
greys, and a magnet's blue and red. The page sits on a raised card, and the
window takes on a little of the page's own colour.

Animations answer something you did. `ui::spring` moves only a view's picture,
so clicks and layout are right from the first frame, and `ui::animate` changes
real sizes and positions. Both skip the motion when Reduce Motion is on. WebKit
pauses hidden windows, so built-in pages play their entrance only when visible. The find bar, messages and
suggestions are `ui::Floating` panels, so opening one never moves the page.

## Decisions worth knowing

- **Built-in pages are protected.** They show your history, so `policy` and
  `scheme.rs` both refuse to load them inside a website. Stored text is escaped,
  and only web and file addresses become links.
- **Passwords stay away from pages.** `passwords.js` runs in its own WebKit world,
  which page scripts can't see or send messages from. The site comes from WebKit,
  not the page. A password is sent only after a click in Ferrite's own window, and
  the script checks the host again first, in case the frame has moved. The
  passwords page never contains one.
- **Printing finishes on another thread.** WebKit calls `pdfSaved` there, so it
  goes back to the main thread before touching the window.
- **Links on the downloads, passwords and settings pages carry a key** that changes at every start, so a
  website can't make one that opens a file or deletes a password.
- **Restored tabs wait.** Only the front tab loads at the next start. The others
  keep their address and title in `waiting` until `Browser::wake` first shows
  them.
- **The page is asked for before its window exists.** `new_web` starts WebKit,
  which works in another process while the toolbar is built.
- **History stays in memory.** `Store` reads its files again only if they changed
  on disk, which happens when the Servo version is open too. Changed titles are
  saved together, a few seconds later.
- **Open tabs are saved a second after they change**, not only when quitting.
- **WebKit blocks the ads itself**, from rules it has prepared. `lists.rs` starts a
  second copy of Ferrite with `--update-lists` to download and prepare them, since
  that takes seconds and about 400 MB. Later starts only look the rules up.
- **Each tab has its own rules.** `blocker::follow` gives them out as a page is
  about to load, so allowing ads on a site needs nothing prepared again.
- **Files are replaced, not edited.** Each save writes a temporary file and
  renames it, so a crash can't leave half a file.
- **Private tabs share a WebKit configuration** within their window, which gives
  them one temporary cookie store that normal tabs never see.
- **Don't call AppKit inside `with_store`.** AppKit can call back into Ferrite,
  which would borrow the store twice and stop the app.
