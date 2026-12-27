//! `cargo run --features selftest`: uses the browser through its own controls
//! against a small local site, prints one line per check, then quits.
//! Everything it saves, pictures of its own window included, goes in
//! FERRITE_DATA_DIR, which must be set.

use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;

use crate::downloads::downloads_dir;

type Step = (&'static str, Box<dyn Fn() -> bool>);

const EMBED: &str = "<title>blocked</title><iframe src=ferrite://history onload=\"try{if(this.contentWindow.location.href!='about:blank')document.title='LEAK'}catch(e){document.title='LEAK'}\"></iframe>";

const ADS: &str = "<title>clean</title><script>document.write('<script src=http://localhost:' + location.port + '/ad.js><\\/script>')</script>";

fn serve(listener: TcpListener) {
    for mut stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            let n = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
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

/// Ends the page's own process, as a real crash would.
fn crash() -> bool {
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
        s("open a page", go("crash")),
        s("  arrives", || now().title() == "Before"),
        s("crash it", crash),
        s("  comes back by itself", || now().title() == "Reloaded" && status("crashed, so Ferrite reloaded it")),
        s("crash it again", crash),
        s("  stops trying", || status("keeps crashing")),
        s("reload", || menu(sel!(pageReload:))),
        s("  works", || now().title() == "Reloaded"),
        s("  open tabs are already saved", || app::with_store(|s| s.session()).last().map_or(false, |u| u.ends_with("/crash"))),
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
        s("close private window", || { now().window().performClose(None); true }),
        s("  closes", || !now().is_private()),
        s("real site", || enter("en.wikipedia.org/wiki/Rust_(programming_language)")),
        s("  loads", || !unsafe { now().ivars().web.isLoading() } && now().title().contains("Rust") && now().url().starts_with("https://en.wikipedia.org/")),
        s("(let it settle)", || true),
        s("picture: wikipedia", || shot("wikipedia")),
    ]
}

pub fn start() {
    let dir = std::env::var("FERRITE_DATA_DIR").expect("set FERRITE_DATA_DIR for the self-test");
    // Keeps the test download out of the real Downloads folder.
    std::env::set_var("HOME", &dir);
    std::fs::create_dir_all(downloads_dir()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let steps = steps(format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port()));
    std::thread::spawn(move || serve(listener));

    let (next, failed, tries) = (Cell::new(0), Cell::new(0), Cell::new(0));
    let tick = RcBlock::new(move |_: ptr::NonNull<NSTimer>| {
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
