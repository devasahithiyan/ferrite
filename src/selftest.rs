//! `cargo run --features selftest`: uses the browser through its own controls
//! against a small local site, prints one line per check, then quits.
//! Everything it saves, pictures of its own window included, goes in
//! FERRITE_DATA_DIR, which must be set.

use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;

use crate::downloads::downloads_dir;
use crate::keychain;

thread_local! {
    static SITE: Cell<u16> = const { Cell::new(0) };
}

type Step = (&'static str, Box<dyn Fn() -> bool>);

const EMBED: &str = "<title>blocked</title><iframe src=ferrite://history onload=\"try{if(this.contentWindow.location.href!='about:blank')document.title='LEAK'}catch(e){document.title='LEAK'}\"></iframe>";

const PASSWORDS_START: &str = "remove passwords left by a stopped test";
const PASSWORDS_END: &str = "remove test passwords";
/// Awkward on purpose.
const PASSWORD: &str = "p\"4's \\ é<b>";
const LOGIN: &str = "<title>Sign in</title><form method=post action=/welcome><input id=u name=u autocomplete=username><input id=p name=p type=password><button id=go>Sign in</button></form>";

/// Each field is inside its own web component, as on Reddit.
const PARTS: &str = "<title>Parts</title><x-f></x-f><x-f></x-f><script>document.querySelectorAll('x-f').forEach((e, n) => e.attachShadow({mode: 'open'}).innerHTML = n ? '<input type=password>' : '<input autocomplete=username>'); const part = n => document.querySelectorAll('x-f')[n].shadowRoot.querySelector('input')</script>";

const LISTED: &str = "<title>clean</title><p class=promo>Buy</p><script>if(getComputedStyle(document.querySelector('.promo')).display!='none')document.title='promo';for(const s of ['ad','track'])document.write('<script src=http://localhost:'+location.port+'/'+s+'.js><\\/script>')</script>";
const ADS: &str = "<title>clean</title><script>document.write('<script src=http://localhost:' + location.port + '/ad.js><\\/script>')</script>";

fn serve(listener: TcpListener) {
    for mut stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            let mut request = String::new();
            // Closing with part of a form unread would break the connection.
            loop {
                let n = stream.read(&mut buffer).unwrap_or(0);
                request += &String::from_utf8_lossy(&buffer[..n]);
                let length = request.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ")?.parse().ok());
                let body = request.split_once("\r\n\r\n").map(|(_, b)| b.len());
                if n == 0 || body.map_or(false, |b| b >= length.unwrap_or(0)) {
                    break;
                }
            }
            let (extra, body) = match request.split(' ').nth(1).unwrap_or("") {
                "/one" => ("", "<title>Page one</title><h1>Page one</h1><a id=two href=/two>Go to page two</a>"),
                "/two" => ("", "<title>Page two</title><h1>The second page</h1><a id=blank target=_blank href=/one>Page one in a new tab</a>"),
                "/crash" => ("", "<title>Before</title><script>if(sessionStorage.n)document.title='Reloaded';sessionStorage.n=1</script>"),
                "/ads" => ("", ADS),
                "/ad.js" => ("", "document.title = 'AD'"),
                "/slow" => {
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Disposition: attachment; filename=\"big <b>.zip\"\r\nContent-Length: 40000000\r\n\r\n");
                    // About 20 seconds, unless it's cancelled.
                    while stream.write_all(&[0; 200_000]).is_ok() {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    return;
                }
                "/print" => ("", "<title>Ticket</title><h1>Ticket 42</h1><p>Row F, seat 7</p><div style='height:1500px'></div><p>Second page</p>"),
                "/Cargo.toml" => ("", "[package]\nversion = \"99.1.0\"\n"),
                "/login" | "/login-again" => ("", LOGIN),
                "/parts" => ("", PARTS),
                "/framed" => ("", "<title>Framed</title><iframe src=/login></iframe>"),
                "/welcome" => ("", "<title>Welcome</title><h1>You're signed in</h1>"),
                "/later" => ("", "<title>Later</title><h1>Opened later</h1>"),
                "/easylist.txt" => ("Content-Type: text/plain\r\n", "[Adblock Plus 2.0]\n/ad.js$third-party\n127.0.0.1##.promo\n"),
                "/easyprivacy.txt" => ("Content-Type: text/plain\r\n", "[Adblock Plus 2.0]\n/track.js$third-party\n"),
                "/listed" => ("", LISTED),
                "/secret" => ("", "<title>Secret</title><h1>Private visit</h1>"),
                "/embed" => ("", EMBED),
                "/file" => ("Content-Disposition: attachment; filename=\"report.txt\"\r\n", "hello"),
                _ => ("", "<title>Other</title>"),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        });
    }
}

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().unwrap()
}

/// The newest tab, which is the selected one throughout this test.
fn now() -> Retained<Browser> {
    app::tabs().last().cloned().expect("an open tab")
}

/// Clicks with real mouse events, through the window.
fn click(view: &NSView) -> bool {
    let window = view.window().unwrap();
    let at = view.convertRect_toView(view.bounds(), None);
    let at = NSPoint::new(at.origin.x + at.size.width / 2.0, at.origin.y + at.size.height / 2.0);
    let event = |kind| {
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, at, NSEventModifierFlags::empty(), 0.0, window.windowNumber(), None, 0, 1, 1.0,
        )
        .unwrap()
    };
    // Queued first, because handling the press waits for the release.
    NSApplication::sharedApplication(mtm()).postEvent_atStart(&event(NSEventType::LeftMouseUp), false);
    window.sendEvent(&event(NSEventType::LeftMouseDown));
    true
}

/// Sends an action to the current tab, or to the app if tabs don't handle it.
fn menu(action: Sel) -> bool {
    let app = NSApplication::sharedApplication(mtm());
    let tab = now();
    let target: Option<&AnyObject> = if tab.respondsToSelector(action) { Some(&tab) } else { None };
    unsafe { app.sendAction_to_from(action, target, None) }
}

fn js(code: &str) -> bool {
    unsafe { now().ivars().web.evaluateJavaScript_completionHandler(&NSString::from_str(code), None) };
    true
}

/// Puts the answer in the page's title, where `title` can see it.
fn check(code: &str) {
    js(&format!("document.title = String({code})"));
}

fn at_page(name: &str) -> bool {
    now().url().ends_with(name) && !unsafe { now().ivars().web.isLoading() }
}

fn sign_in(user: &str, password: &str, to: &str) -> bool {
    js(&format!("u.value = {user:?}; p.value = {password:?}; for (const e of [u, p]) e.dispatchEvent(new Event('input', {{bubbles: true}})); document.forms[0].action = '{to}'; go.click()"))
}

/// Page one's address as someone would type it.
fn site_text() -> String {
    let port = SITE.with(|s| s.get());
    format!("127.0.0.1:{port}/one")
}

/// Whether the password strip is showing this.
fn asks(text: &str) -> bool {
    let panel = now();
    let panel = panel.passwords();
    panel.strip.is_open() && panel.question().contains(text)
}

fn forget_test_passwords() -> bool {
    // The self-test has its own part of the Keychain, so these are all its own.
    keychain::accounts().iter().all(|(site, user)| keychain::delete(site, user)) && keychain::accounts().is_empty()
}

/// Ends the page's own process, as a real crash would.
fn crash() -> bool {
    // A covered window waits until it can be seen before it reloads.
    now().window().orderFrontRegardless();
    let id: i32 = unsafe { msg_send![&*now().ivars().web, _webProcessIdentifier] };
    id > 1 && std::process::Command::new("/bin/kill").args(["-9", &id.to_string()]).status().map_or(false, |s| s.success())
}

fn enter(text: &str) -> bool {
    let tab = now();
    let field = &tab.ivars().capsule.field;
    tab.select_address();
    field.setStringValue(&NSString::from_str(text));
    unsafe { field.sendAction_to(field.action(), field.target().as_deref()) }
}

/// The page is loaded and the address bar agrees.
fn at(url: &str) -> bool {
    let tab = now();
    let shown = tab.ivars().capsule.field.stringValue().to_string();
    tab.url() == url && !unsafe { tab.ivars().web.isLoading() } && (url == HOME || shown == url)
}

fn status(text: &str) -> bool {
    let tab = now();
    let s = &tab.ivars().status;
    tab.ivars().toast.is_open() && s.stringValue().to_string().contains(text)
}

fn tab_count() -> usize {
    now().ivars().window.tabbedWindows().map_or(1, |t| t.count())
}

/// Draws this app's own window, then the page, into image files.
fn shot(name: &'static str) -> bool {
    let tab = now();
    let window = &tab.ivars().window;
    let bar = window.tabGroup().map_or(false, |g| g.isTabBarVisible());
    println!("     {name}: loading {}, on screen {}", unsafe { tab.ivars().web.isLoading() }, window.occlusionState().contains(NSWindowOcclusionState::Visible));
    println!("     tab bar visible: {bar}, height above page area: {}", window.frame().size.height - window.contentLayoutRect().size.height);
    let dir = crate::store::Store::default_dir();
    let frame = unsafe { tab.ivars().window.contentView().unwrap().superview() }.unwrap();
    let rep = frame.bitmapImageRepForCachingDisplayInRect(frame.bounds()).unwrap();
    frame.cacheDisplayInRect_toBitmapImageRep(frame.bounds(), &rep);
    let page = dir.join(format!("{name}-page.tiff"));
    let done = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
        if let Some(data) = unsafe { image.as_ref() }.and_then(|i| i.TIFFRepresentation()) {
            let _ = std::fs::write(&page, data.to_vec());
        }
    });
    unsafe { tab.ivars().web.takeSnapshotWithConfiguration_completionHandler(None, &done) };
    let window = rep.TIFFRepresentation();
    window.map_or(false, |d| std::fs::write(dir.join(format!("{name}-window.tiff")), d.to_vec()).is_ok())
}

fn steps(site: String) -> Vec<Step> {
    fn s(name: &'static str, f: impl Fn() -> bool + 'static) -> Step {
        (name, Box::new(f))
    }
    let is_at = |page: &str| {
        let url = format!("{site}/{page}");
        move || at(&url)
    };
    let go = |page: &str| {
        let typed = format!("{}/{page}", site.trim_start_matches("http://"));
        move || enter(&typed)
    };
    let host = site.trim_start_matches("http://").to_string();
    let other = site.replace("127.0.0.1", "localhost");
    vec![
        s("  starts on the home page", || at(HOME) && app::tabs().len() == 1),
        s("  address bar is ready for typing", || {
            let tab = now();
            tab.ivars().capsule.field.currentEditor().is_some() && tab.ivars().capsule.looks_focused()
        }),
        s("picture: home", || shot("home")),
        s("type an address", go("one")),
        s("  page loads", is_at("one")),
        s("click the star", || click(&now().ivars().capsule.star.button)),
        s("  bookmarks it", || status("Bookmark added") && app::with_store(|s| s.bookmarks.len() == 1)),
        s("picture: page", || shot("page")),
        s("  address bar loses its outline", || !now().ivars().capsule.looks_focused()),
        s("follow a link", || js("document.querySelector('#two').click()")),
        s("  arrives", is_at("two")),
        s("back", || menu(sel!(pageBack:))),
        s("  arrives", is_at("one")),
        s("forward", || menu(sel!(pageForward:))),
        s("  arrives", is_at("two")),
        s("find missing text", || {
            menu(sel!(showFind:));
            now().ivars().find_field.setStringValue(ns_string!("zebra"));
            menu(sel!(findNext:))
        }),
        s("  says no matches", || now().ivars().find_result.stringValue().to_string() == "No matches"),
        s("find present text", || {
            now().ivars().find_field.setStringValue(ns_string!("second"));
            menu(sel!(findNext:))
        }),
        s("  message clears", || now().ivars().find_result.stringValue().is_empty()),
        s("picture: find", || shot("find")),
        s("close find", || menu(sel!(hideFind:)) && !now().ivars().find.is_open()),
        s("zoom", || menu(sel!(zoomPageIn:)) && status("Zoom 110%") && menu(sel!(zoomPageReset:))),
        s("target=_blank link", || js("document.querySelector('#blank').click()")),
        s("  opens a tab", is_at("one")),
        s("  in the same window", || app::tabs().len() == 2 && tab_count() == 2),
        s("picture: tabs", || shot("tabs")),
        s("page confirm()", || js("document.title = confirm('Sure?') ? 'yes' : 'no'")),
        s("answer OK", || {
            NSApplication::sharedApplication(mtm()).stopModalWithCode(NSAlertFirstButtonReturn);
            true
        }),
        s("  page gets the answer", || now().title() == "yes"),
        s("download", || js("location.href = '/file'")),
        s("  is saved", || status("Saved report.txt") && downloads_dir().join("report.txt").exists()),
        s("a slow download", || js("location.href = '/slow'")),
        s("downloads page", || menu(sel!(openDownloads:))),
        s("  shows both", || at("ferrite://downloads") && downloads::running() == 1 && { check("document.querySelectorAll('li').length == 2 && !document.querySelector('li b b') && document.querySelector('progress').value > .05"); now().title() == "true" }),
        s("picture: downloads", || shot("downloads")),
        s("website-made link", || js("document.title = ''; location.href = 'ferrite://downloads/clear/0?0'")),
        s("  does nothing", || now().title() == "Downloads" && downloads::running() == 1 && { check("document.querySelectorAll('li').length == 2"); true }),
        s("cancel it", || js("document.querySelector('a[href*=cancel]').click()")),
        s("  stops and leaves no file", || downloads::running() == 0 && std::fs::read_dir(downloads_dir()).unwrap().count() == 1),
        s("  says so", || { check("document.querySelector('li span').textContent == 'Cancelled'"); now().title() == "true" }),
        s("  is kept for next time", || crate::store::read(&crate::store::Store::default_dir().join("downloads.tsv")).len() == 1),
        s("page with an ad", go("ads")),
        s("  ad is blocked", || at_page("ads") && now().title() == "clean"),
        s("(let it settle)", || true),
        s("  and stays blocked", || now().title() == "clean"),
        s("allow ads here", || menu(sel!(toggleAdsHere:))),
        s("  ad loads", || now().title() == "AD" && status("Allowing ads on 127.0.0.1")),
        s("block them again", || menu(sel!(toggleAdsHere:))),
        s("  ad is gone", || now().title() == "clean"),
        s("get the public lists", || { crate::lists::update(true, mtm()); true }),
        s("  are prepared", || status("up to date")),
        s("page with ads the lists know", go("listed")),
        s("  has none", || at_page("listed") && now().title() == "clean"),
        s("allow ads here", || menu(sel!(toggleAdsHere:))),
        s("  all of them are back", || now().title() == "promo+AD" || now().title() == "AD"),
        s("block them again", || menu(sel!(toggleAdsHere:))),
        s("  none again", || now().title() == "clean"),
        s("  settings say so", || crate::lists::summary().starts_with("EasyList and EasyPrivacy, ")),
        s("open a page", go("crash")),
        s("  arrives", || now().title() == "Before"),
        s("crash it", crash),
        s("  keeps its address", || now().url().ends_with("/crash")),
        s("  comes back by itself", || now().title() == "Reloaded" && status("crashed, so Ferrite reloaded it")),
        s("crash it again", crash),
        s("  stops trying", || status("keeps crashing")),
        s("reload", || menu(sel!(pageReload:))),
        s("  works", || now().title() == "Reloaded"),
        s("  open tabs are already saved", || app::with_store(|s| s.session()).iter().max_by_key(|p| p.time).map_or(false, |p| p.url.ends_with("/crash"))),
        s("back to page one", go("one")),
        s("  arrives", is_at("one")),
        s("put back three tabs", || {
            let page = |name: &str, time| crate::store::Entry { time, url: format!("http://{}", site_text().replace("one", name)), title: format!("Saved {name}") };
            app::restore(vec![page("print", 0), page("two", 1), page("later", 0)]);
            true
        }),
        s("  the right one is selected", || {
            let shown: Vec<bool> = app::tabs().iter().rev().take(3).map(|t| crate::browser::is_selected(t.window())).collect();
            let tabs = app::tabs();
            shown == [false, true, false] && tabs[tabs.len() - 2].title() == "Page two"
        }),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("  the others wait, with their titles", || { let t = now(); t.title() == "Saved later" && t.url().ends_with("/later") && t.ivars().waiting.borrow().is_some() && unsafe { t.ivars().web.URL() }.is_none() }),
        s("  and would be saved again", || app::with_store(|s| s.session()).iter().filter(|p| p.title.starts_with("Saved") || p.title == "Page two").count() == 3),
        s("look at the last one", || { now().window().makeKeyAndOrderFront(None); now().window().orderFrontRegardless(); true }),
        s("  loads now", || now().title() == "Later" && now().ivars().waiting.borrow().is_none()),
        s("close those tabs", || { let n = app::tabs().len(); app::tabs().iter().skip(n - 3).for_each(|t| t.window().performClose(None)); true }),
        s("  gone", || !now().title().contains("Later") && !now().url().ends_with("/two")),
        s("page to print", go("print")),
        s("  arrives", is_at("print")),
        s("save as PDF", || { now().save_pdf(&downloads_dir().join("ticket.pdf")); true }),
        s("  is a PDF", || std::fs::read(downloads_dir().join("ticket.pdf")).map_or(false, |b| b.starts_with(b"%PDF") && b.len() > 2000)),
        s("  says so", || status("PDF saved")),
        s("page prints itself", || js("window.print()")),
        s("  opens the print panel", || now().ivars().window.attachedSheet().is_some()),
        s("cancel it", || { let tab = now(); let w = &tab.ivars().window; w.endSheet_returnCode(&w.attachedSheet().unwrap(), 0); true }),
        s("  closes", || now().ivars().window.attachedSheet().is_none()),
        s("settings", || menu(sel!(openSettings:))),
        s("  loads", || at("ferrite://settings")),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("picture: settings", || shot("settings")),
        s("website-made settings link", || js("location.href = 'ferrite://settings/search/1?0'")),
        s("  changes nothing", || at_page("?0") && crate::settings::get("search").is_none()),
        s("choose DuckDuckGo", || js("[...document.links].find(a => a.textContent == 'DuckDuckGo').click()")),
        s("  is used and saved", || address::search("a b") == "https://duckduckgo.com/?q=a%20b" && crate::settings::get("search").as_deref() == Some("DuckDuckGo")),
        s("  page shows it", || { check("document.querySelector('i').textContent"); now().title() == "DuckDuckGo" }),
        s("back to Google", || js("[...document.links].find(a => a.textContent == 'Google').click()")),
        s("  is used", || address::search("a").contains("google")),
        s("set a home page", || !crate::settings::set_home("two words") && crate::settings::set_home(&site_text())),
        s("go home", || menu(sel!(goHome:))),
        s("  opens it", || now().title() == "Page one"),
        s("new tab", || menu(sel!(newTab:))),
        s("  shows the home page", || now().url().ends_with("/one") && now().title() == "Page one"),
        s("  is still ready for typing", || now().ivars().capsule.field.currentEditor().is_some()),
        s("close it", || { now().window().performClose(None); true }),
        s("undo that", || { crate::settings::set("home", None); true }),
        s("check for updates", || { crate::updates::check(&format!("http://{}", site_text().replace("/one", "/Cargo.toml")), true); true }),
        s("  finds one", || status("Ferrite 99.1.0 is available")),
        s("settings again", || menu(sel!(openSettings:))),
        s("  shows it", || { check("document.body.innerText.includes('Ferrite 99.1.0')"); now().title() == "true" }),
        s("check without internet", || { crate::updates::check("http://127.0.0.1:1/", true); true }),
        s("  says it couldn't", || status("couldn't check for updates")),
        s("import a bookmark twice", || {
            let two = || crate::import::from_html("<A HREF=\"https://imported.example/\">Imported</A><A HREF=\"javascript:x\">No</A>");
            app::with_store(|s| s.add_bookmarks(two()) == 1 && s.add_bookmarks(two()) == 0 && s.bookmarks.last().unwrap().title == "Imported")
        }),
        s("back to page one", go("one")),
        s("  arrives", is_at("one")),
        s(PASSWORDS_START, forget_test_passwords),
        s("sign-in page", go("login")),
        s("  arrives", is_at("login")),
        s("  page can't see the password script", || { check("typeof fillSignIn == 'undefined' && !(window.webkit && webkit.messageHandlers && webkit.messageHandlers.passwords)"); now().title() == "true" }),
        s("sign in", || sign_in("deva", PASSWORD, "/welcome")),
        s("  offers to save", || asks("Save the password for deva on 127.0.0.1")),
        s("(let it settle)", || true),
        s("picture: save password", || shot("save")),
        s("  nothing is saved yet", || keychain::accounts().is_empty()),
        s("save it", || menu(sel!(acceptPassword:))),
        s("  is in the Keychain", { let host = host.clone(); move || keychain::password(&host, "deva").as_deref() == Some(PASSWORD) }),
        s("sign-in page again", go("login")),
        s("  arrives", is_at("login")),
        s("click in the name field", || js("u.focus()")),
        s("  offers to fill in", || asks("Sign in to 127.0.0.1")),
        s("(let it settle)", || true),
        s("picture: fill in", || shot("fill")),
        s("  nothing is filled in yet", || { check("p.value + u.value == ''"); now().title() == "true" }),
        s("fill it in", || menu(sel!(acceptPassword:))),
        s("  fills both", || { check(&format!("u.value == 'deva' && p.value == {PASSWORD:?}")); now().title() == "true" }),
        s("same password again", || js("go.click()")),
        s("  arrives", || now().title() == "Welcome"),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("  doesn't ask", || !now().passwords().strip.is_open()),
        s("sign-in form in a frame", go("framed")),
        s("  arrives", is_at("framed")),
        s("click in it", || js("frames[0].document.querySelector('#u').focus()")),
        s("  offers to fill in", || asks("Sign in to 127.0.0.1")),
        s("fill it in", || menu(sel!(acceptPassword:))),
        s("  fills the frame", || { check(&format!("frames[0].document.querySelector('#p').value == {PASSWORD:?}")); now().title() == "true" }),
        s("sign-in form made of web components", go("parts")),
        s("  arrives", is_at("parts")),
        s("click in it", || js("part(0).focus()")),
        s("  offers to fill in", || asks("Sign in to 127.0.0.1")),
        s("fill it in", || menu(sel!(acceptPassword:))),
        s("  fills both", || { check(&format!("part(0).value == 'deva' && part(1).value == {PASSWORD:?}")); now().title() == "true" }),
        s("another site", { let other = other.clone(); move || enter(&format!("{other}/login")) }),
        s("  arrives", { let other = other.clone(); move || at(&format!("{other}/login")) }),
        s("click in the name field", || js("u.focus()")),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("  isn't offered the password", || !now().passwords().strip.is_open()),
        s("fill in the wrong site", { let host = host.clone(); move || crate::passwords::fill_in_page(&now().ivars().web, &host, "deva", "wrong place") }),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("  is refused by the page script", || { check("p.value + u.value == ''"); now().title() == "true" }),
        s("fill in the right site", { let other = other.trim_start_matches("http://").to_string(); move || crate::passwords::fill_in_page(&now().ivars().web, &other, "deva", "right place") }),
        s("  works, so that check means something", || { check("p.value == 'right place'"); now().title() == "true" }),
        s("sign-in page", go("login")),
        s("  arrives", is_at("login")),
        s("wrong password", || sign_in("deva", "mistake", "/login-again")),
        s("  asks again", is_at("login-again")),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("  doesn't offer to save it", || !asks("password")),
        s("changed password", || sign_in("deva", "new one", "/welcome")),
        s("  offers to update", || asks("Update the password for deva")),
        s("update it", || menu(sel!(acceptPassword:))),
        s("  is changed", { let host = host.clone(); move || keychain::password(&host, "deva").as_deref() == Some("new one") && keychain::accounts().len() == 1 }),
        s("sign-in page", go("login")),
        s("  arrives", is_at("login")),
        s("sign in without leaving the page", || js("document.forms[0].onsubmit = e => { e.preventDefault(); setTimeout(() => e.target.remove(), 300) }; u.value = 'sam'; p.value = 'x'; p.dispatchEvent(new Event('input', {bubbles: true})); go.click()")),
        s("  offers to save", || asks("Save the password for sam")),
        s("never for this site", || menu(sel!(neverPassword:))),
        s("sign-in page", go("login")),
        s("  arrives", is_at("login")),
        s("sign in", || sign_in("sam", "x", "/welcome")),
        s("  arrives", || now().title() == "Welcome"),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("  doesn't ask", || !now().passwords().strip.is_open()),
        s("import passwords", || {
            let file = "name,url,username,password\nx,https://imported.example/login,me,\"a,b\"\n";
            crate::import::add_passwords(file) == (1, 0, 0)
                && crate::import::add_passwords(&file.replace("a,b", "older")) == (0, 1, 0)
                && keychain::password("imported.example", "me").as_deref() == Some("a,b")
                && keychain::delete("imported.example", "me")
        }),
        s("passwords page", || menu(sel!(openPasswords:))),
        s("  lists it without the password", || at("ferrite://passwords") && { check("document.querySelectorAll('li').length == 2 && document.body.innerText.includes('deva') && !document.documentElement.outerHTML.includes('new one')"); now().title() == "true" }),
        s("picture: passwords", || shot("passwords")),
        s("ask again for that site", || js("[...document.links].find(a => a.textContent == 'Ask again').click()")),
        s("  leaves the list", || { check("document.querySelectorAll('li').length == 1"); now().title() == "true" }),
        s(PASSWORDS_END, forget_test_passwords),
        s("back to page one", go("one")),
        s("  arrives", is_at("one")),
        s("close tab", || menu(sel!(performClose:)) || { now().window().performClose(None); true }),
        s("  one left", || app::tabs().len() == 1),
        s("reopen closed tab", || menu(sel!(reopenTab:))),
        s("  is back", is_at("one")),
        s("type part of an address", || {
            let tab = now();
            tab.select_address();
            tab.ivars().capsule.field.setStringValue(ns_string!("page"));
            tab.suggest();
            tab.ivars().suggestions.step(1);
            tab.ivars().suggestions.panel.is_open()
        }),
        s("  suggests a visited page", || now().ivars().suggestions.url(None).map_or(false, |u| u.contains("127.0.0.1"))),
        s("picture: suggestions", || shot("suggestions")),
        s("press return", || {
            let field = now().ivars().capsule.field.clone();
            unsafe { field.sendAction_to(field.action(), field.target().as_deref()) }
        }),
        s("  opens it", || now().title().starts_with("Page") && !now().ivars().suggestions.panel.is_open()),
        s("address bar fills the toolbar", || now().ivars().capsule.view.frame().size.width > 700.0),
        s("unreachable site", || enter("localhost:59999")),
        s("  shows the error page", || now().title() == "Page didn't load"),
        s("picture: error", || shot("error")),
        s("history", || menu(sel!(showHistory:))),
        s("  has page titles", || app::with_store(|s| s.history.iter().all(|e| !e.title.is_empty()))),
        s("  loads", || at("ferrite://history") && now().title() == "History"),
        s("picture: history", || shot("history")),
        s("site embeds history", go("embed")),
        s("  is blocked", || now().title() == "blocked"),
        s("start page", || menu(sel!(goHome:))),
        s("  loads", || at(HOME)),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("picture: start", || shot("start")),
        s("private window", || menu(sel!(newPrivateWindow:))),
        s("  is separate", || now().is_private() && tab_count() == 1),
        s("visit a page", go("secret")),
        s("  arrives", is_at("secret")),
        s("  isn't in history", || app::with_store(|s| s.history.iter().all(|e| !e.url.contains("secret")))),
        s("picture: private", || shot("private")),
        s("sign-in page", go("login")),
        s("  arrives", is_at("login")),
        s("sign in", || sign_in("sam", "x", "/welcome")),
        s("  arrives", || now().title() == "Welcome (Private)" || now().title() == "Welcome"),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("(let it settle)", || true),
        s("  doesn't offer to save", || !now().passwords().strip.is_open()),
        s("close private window", || { now().window().performClose(None); true }),
        s("  closes", || !now().is_private()),
        s("real site", || enter("en.wikipedia.org/wiki/Rust_(programming_language)")),
        s("  loads", || !unsafe { now().ivars().web.isLoading() } && now().title().contains("Rust") && now().url().starts_with("https://en.wikipedia.org/")),
        s("(let it settle)", || true),
        s("picture: wikipedia", || shot("wikipedia")),
    ]
}

pub fn start() {
    std::env::var("FERRITE_DATA_DIR").expect("set FERRITE_DATA_DIR for the self-test");
    std::fs::create_dir_all(downloads_dir()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    // SAFETY: nothing else runs yet that reads the environment.
    std::env::set_var("FERRITE_LISTS", format!("http://{}/", listener.local_addr().unwrap()));
    SITE.with(|s| s.set(listener.local_addr().unwrap().port()));
    let mut steps = steps(format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port()));
    // FERRITE_PART=passwords runs only those checks, and =rest all the others.
    let find = |name| steps.iter().position(|s| s.0 == name).unwrap();
    let passwords = find(PASSWORDS_START)..find(PASSWORDS_END) + 1;
    match std::env::var("FERRITE_PART").as_deref() {
        Ok("passwords") => steps = steps.drain(passwords).collect(),
        Ok("rest") => drop(steps.drain(passwords)),
        _ => {}
    }
    std::thread::spawn(move || serve(listener));

    let (next, failed, tries) = (Cell::new(0), Cell::new(0), Cell::new(0));
    let tick = RcBlock::new(move |_: ptr::NonNull<NSTimer>| {
        // The first tab opens once the ad blocker is ready.
        if app::tabs().is_empty() {
            return;
        }
        let n = next.replace(next.get() + 1);
        if let Some((name, step)) = steps.get(n) {
            let ok = step();
            // Indented steps are checks: give the page up to 8 seconds.
            if !ok && name.starts_with("  ") && tries.get() < 20 {
                tries.set(tries.get() + 1);
                return next.set(n);
            }
            tries.set(0);
            println!("{} {name}", if ok { "ok  " } else { "FAIL" });
            if !ok {
                failed.set(failed.get() + 1);
                let tab = now();
                println!("     url={} title={} status={}", tab.url(), tab.title(), tab.ivars().status.stringValue());
            }
        } else if n == steps.len() {
            println!("{} failed", failed.get());
            menu(sel!(terminate:));
        }
    });
    // Common modes, so it keeps going while a dialog is open.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(0.4, true, &tick);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
    }
}
