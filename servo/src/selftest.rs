//! `FERRITE_DATA_DIR=folder cargo run --release --features selftest`: drives
//! the real window with real events, prints what works, saves pictures in the
//! folder, and quits.

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::time::{Duration, Instant};

use objc2_app_kit::{NSMenu, NSModalResponse};
use objc2_foundation::NSString;
use servo::{JSValue, LoadStatus};
use winit::event_loop::EventLoopProxy;

use crate::browser::{Browser, HOME};
use crate::menus::Edit;
use crate::store::Store;
use crate::{send, with_store, Cmd, Event, Shell};

type Step = (&'static str, Box<dyn Fn(&Rc<Shell>) -> bool>);
const LIMIT: Duration = Duration::from_secs(12);

thread_local! {
    static STEPS: RefCell<Vec<Step>> = const { RefCell::new(Vec::new()) };
    static BEGAN: Cell<Option<Instant>> = const { Cell::new(None) };
    static FAILED: Cell<usize> = const { Cell::new(0) };
    static ANSWER: RefCell<Option<String>> = const { RefCell::new(None) };
    static CHOICE: Cell<Option<&'static str>> = const { Cell::new(None) };
}

fn page(path: &str) -> &'static str {
    match path {
        "/one" => "<title>Page one</title><style>*{margin:0}a{display:block;height:100px;font-size:40px}</style><a href=/two>Go to page two</a><a href=/three target=_blank>New tab</a>",
        "/two" => "<title>Page two</title><h1>Two</h1>",
        "/three" => "<title>Page three</title><h1>Three</h1>",
        "/long" => "<title>Long</title><style>*{margin:0}</style><div style='height:6000px;background:linear-gradient(red,blue)'></div>",
        "/ask" => "<title>Ask</title><body onclick=\"document.title=confirm('Sure?')?'yes':'no'\" style='height:100vh'>",
        "/form" => "<title>Form</title><style>*{margin:0}input,select{display:block;width:600px;height:100px;font-size:40px}</style><input id=t><select id=s><option>Red<option>Green<option>Blue</select>",
        "/plain" => "<title>Plain</title><p>Text <a href=/two>link</a>",
        "/dark" => "<title>Dark</title><meta name=color-scheme content='light dark'><style>.i{fill:currentColor}b{color:#0f0}</style>Text <b><svg id=v class=i width=40 height=40><path d='M0 0h40v40H0z'/></svg></b>",
        "/popup" => "<title>Popup</title><script>open('/three')</script>",
        "/peek" => "<title>Peek</title><iframe src='ferrite://history' onload=\"try{document.title=this.contentDocument.body.innerText}catch(e){document.title='blocked'}\"></iframe><script>setTimeout(()=>location='ferrite://history',500)</script>",
        _ => "<title>Missing</title>",
    }
}

fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let site = format!("http://{}", listener.local_addr().expect("an address"));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0; 4096];
            let n = stream.read(&mut request).unwrap_or(0);
            let text = String::from_utf8_lossy(&request[..n]).to_string();
            let body = page(text.split(' ').nth(1).unwrap_or("/"));
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: seen=1; Max-Age=9999\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    site
}

pub fn start(proxy: EventLoopProxy<Event>) {
    assert!(std::env::var_os("FERRITE_DATA_DIR").is_some(), "set FERRITE_DATA_DIR, to keep your own data out of this");
    // FERRITE_PROBE="address script" looks at one page instead.
    let probe = std::env::var("FERRITE_PROBE").ok();
    STEPS.with(|s| s.replace(match probe.as_deref().and_then(|p| p.split_once(' ')) {
        Some((url, script)) => look(url.into(), script.into()),
        None => {
            let all = steps(serve());
            let from = std::env::var("FERRITE_FROM").ok().and_then(|n| all.iter().position(|s| s.0 == n));
            all.into_iter().skip(from.unwrap_or(0)).collect()
        }
    }));
    std::thread::spawn(move || {
        while proxy.send_event(Event::Tick).is_ok() {
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

/// Answers a page's menu, since real ones wait for the user.
pub fn menu_choice(menu: &NSMenu) -> Option<usize> {
    let wanted = CHOICE.take()?;
    let item = menu.itemWithTitle(&NSString::from_str(wanted));
    if item.is_none() {
        println!("     no {wanted:?} in the menu");
    }
    item.map(|i| i.tag() as usize)
}

fn now(shell: &Shell) -> Rc<Browser> {
    shell.tab(None).expect("an open tab")
}

fn done(tab: &Browser) -> bool {
    tab.view().map_or(false, |v| v.load_status() == LoadStatus::Complete)
}

/// Runs a script, and waits until its answer is `expected`.
fn answers(script: &'static str, expected: &'static str) -> impl Fn(&Rc<Shell>) -> bool {
    move |shell| {
        if let Some(view) = now(shell).view() {
            view.evaluate_javascript(script, |answer| {
                let text = match answer {
                    Ok(JSValue::String(s)) => s,
                    other => format!("{other:?}"),
                };
                ANSWER.with(|a| a.replace(Some(text)));
            });
        }
        ANSWER.with(|a| a.borrow().as_deref() == Some(expected))
    }
}

fn shot(name: &'static str) -> impl Fn(&Rc<Shell>) -> bool {
    move |shell| {
        now(shell).bar.picture(&Store::default_dir().join(format!("{name}.tiff")));
        true
    }
}

fn look(url: String, script: String) -> Vec<Step> {
    vec![
        ("open", Box::new(move |shell| { now(shell).load(&url); true })),
        ("load", Box::new(|shell| {
            // Some pages never finish.
            let waited = BEGAN.get().map_or(0, |b| b.elapsed().as_secs());
            waited > std::env::var("FERRITE_WAIT").ok().and_then(|w| w.parse().ok()).unwrap_or(12) || waited > 4 && done(&now(shell))
        })),
        ("ask", Box::new(move |shell| {
            if let Some(view) = now(shell).view() {
                view.evaluate_javascript(&script, |answer| {
                    println!("{answer:?}");
                    ANSWER.with(|a| a.replace(Some(String::new())));
                });
            }
            ANSWER.with(|a| a.borrow().is_some())
        })),
        ("picture", Box::new(shot("probe"))),
    ]
}

fn steps(site: String) -> Vec<Step> {
    fn s(name: &'static str, f: impl Fn(&Rc<Shell>) -> bool + 'static) -> Step {
        (name, Box::new(f))
    }
    let run = |cmd: Cmd| move |shell: &Rc<Shell>| shell.proxy.send_event(Event::Do(None, cmd.clone())).is_ok();
    let go = |path: &str| {
        let url = format!("{site}/{path}");
        move |shell: &Rc<Shell>| {
            now(shell).bar.type_address(&url);
            now(shell).bar.press_return();
            true
        }
    };
    let at = |path: &str| {
        let url = format!("{site}/{path}");
        move |shell: &Rc<Shell>| now(shell).url() == url && done(&now(shell)) && now(shell).bar.shown() == url
    };
    let tabs = |n: usize| move |shell: &Rc<Shell>| shell.tabs.borrow().len() == n;
    let rest = || s("(settle)", |_| BEGAN.get().map_or(false, |b| b.elapsed() > Duration::from_millis(900)));
    vec![
        s("start page opens", |b| now(b).url() == HOME && done(&now(b)) && now(b).title() == "New Tab"),
        s("page one", go("one")),
        s("  loads", at("one")),
        s("click a link", |b| { now(b).bar.click(100.0, 50.0, false); true }),
        s("  follows it", at("two")),
        s("back", run(Cmd::Back)),
        s("  returns", at("one")),
        s("bookmark it", run(Cmd::ToggleBookmark)),
        s("  is kept", |_| with_store(|s| s.bookmarks.len() == 1 && s.bookmarks[0].title == "Page one")),
        s("history has titles", |_| with_store(|s| s.history.len() >= 2 && s.history.iter().all(|e| !e.title.is_empty()))),
        s("type part of a name", |b| { now(b).bar.type_address("page"); true }),
        s("  suggests", |b| now(b).bar.suggesting()),
        rest(),
        s("picture: suggestions", shot("suggestions")),
        s("page with a new-tab link", go("one")),
        s("  is open", at("one")),
        s("click a link to a new tab", |b| { println!("     active={}", now(b).bar.is_key()); now(b).bar.click(100.0, 150.0, false); true }),
        s("  opens a tab", tabs(2)),
        s("  loads there", at("three")),
        s("close it", run(Cmd::Close)),
        s("  closes", tabs(1)),
        s("reopen it", run(Cmd::Reopen)),
        s("  comes back", tabs(2)),
        s("  loads again", at("three")),
        s("page opens a pop-up by itself", go("popup")),
        s("  loads", at("popup")),
        // The Return key counts as input only in the page, so this is refused.
        rest(),
        s("  is refused", tabs(2)),
        s("scrolling page", go("long")),
        s("  loads", at("long")),
        s("scroll", |b| {
            use servo::{DevicePoint, InputEvent, Modifiers, WheelDelta, WheelEvent, WheelMode};
            let delta = WheelDelta { x: 0.0, y: -900.0, z: 0.0, mode: WheelMode::DeltaPixel };
            send(&now(b), InputEvent::Wheel(WheelEvent::new(delta, DevicePoint::new(300.0, 300.0).into(), Modifiers::empty())));
            true
        }),
        s("  moves the page", answers("String(scrollY > 100)", "true")),
        s("form", go("form")),
        s("  loads", at("form")),
        s("click the field", |b| { now(b).bar.click(100.0, 50.0, false); true }),
        rest(),
        s("type", |b| { now(b).bar.press("h"); now(b).bar.press("i"); true }),
        s("  arrives", answers("document.querySelector('#t').value", "hi")),
        s("select all, copy", |b| {
            now(b).run(Cmd::Edit(Edit::SelectAll));
            true
        }),
        s("  selects", answers("String(t.selectionEnd - t.selectionStart)", "2")),
        s("open the menu", |b| {
            CHOICE.set(Some("Green"));
            now(b).bar.click(100.0, 150.0, false);
            true
        }),
        s("  chooses", answers("document.querySelector('#s').value", "Green")),
        s("right-click", |b| {
            CHOICE.set(Some("Reload"));
            now(b).bar.click(100.0, 50.0, true);
            true
        }),
        s("  shows a menu", |_| CHOICE.with(|c| { let v = c.get(); v.is_none() })),
        s("  reloads", answers("document.querySelector('#t').value", "")),
        s("page that ignores dark mode", go("plain")),
        s("  loads", at("plain")),
        s("  has dark text", answers("getComputedStyle(document.body).color", "rgb(0, 0, 0)")),
        s("  has document.all", answers("String(document.all !== undefined && !document.all)", "true")),
        s("page that supports dark mode", go("dark")),
        s("  loads", at("dark")),
        s("  has pale text", answers("getComputedStyle(document.body).color", "rgb(232, 232, 232)")),
        s("  has a dark background", answers("getComputedStyle(document.documentElement).backgroundColor", "rgb(30, 30, 30)")),
        s("  colours its icon", answers("document.querySelector('#v').getAttribute('fill')", "rgb(0, 255, 0)")),
        s("dialog", go("ask")),
        s("  loads", at("ask")),
        s("page asks", |b| { now(b).bar.click(100.0, 100.0, false); true }),
        s("  shows a sheet", |b| now(b).bar.sheet().is_some()),
        s("answer it", |b| {
            let tab = now(b);
            let Some(sheet) = tab.bar.sheet() else { return false };
            crate::native(&tab.window).1.endSheet_returnCode(&sheet, 1000 as NSModalResponse);
            true
        }),
        s("  is told yes", |b| now(b).title() == "yes"),
        s("site tries to read history", go("peek")),
        // It never finishes, because its frame was refused.
        s("  opens", |b| now(b).url().ends_with("/peek")),
        rest(),
        rest(),
        s("  can't", |b| !now(b).url().starts_with("ferrite") && !now(b).title().contains("Page")),
        s("zoom in", run(Cmd::Zoom(1))),
        s("  is bigger", |b| now(b).view().map_or(false, |v| v.page_zoom() > 1.05)),
        s("actual size", run(Cmd::Zoom(0))),
        s("history", run(Cmd::Show("ferrite://history"))),
        s("  opens", |b| now(b).title() == "History" && done(&now(b))),
        rest(),
        s("picture: history", shot("history")),
        s("start page", run(Cmd::Show(HOME))),
        s("  opens", |b| now(b).title() == "New Tab" && done(&now(b))),
        rest(),
        s("picture: start", shot("start")),
        s("Wikipedia", |b| {
            now(b).bar.type_address("en.wikipedia.org/wiki/Rust_(programming_language)");
            now(b).bar.press_return();
            true
        }),
        s("  loads", |b| now(b).title().contains("Rust") && done(&now(b))),
        rest(),
        s("picture: wikipedia", shot("wikipedia")),
        s("search Google", |b| { now(b).bar.type_address("rust browser"); now(b).bar.press_return(); true }),
        s("  loads", |b| now(b).url().starts_with("https://www.google.com/") && done(&now(b))),
        rest(),
        s("picture: google", shot("google")),
        s("session is saved", |b| with_store(|s| s.session().len()) == b.tabs.borrow().len()),
    ]
}

/// Returns true when finished.
pub fn tick(shell: &Rc<Shell>) -> bool {
    let Some(first) = STEPS.with(|s| {
        let mut steps = s.borrow_mut();
        if steps.is_empty() { None } else { Some(steps.remove(0)) }
    }) else {
        println!("{} failed", FAILED.get());
        return true;
    };
    let began = BEGAN.get().unwrap_or_else(|| {
        ANSWER.with(|a| a.take());
        BEGAN.set(Some(Instant::now()));
        Instant::now()
    });
    let ok = first.1(shell);
    if !ok && began.elapsed() < LIMIT {
        STEPS.with(|s| s.borrow_mut().insert(0, first));
        return false;
    }
    println!("{} {}", if ok { "ok  " } else { "FAIL" }, first.0);
    if !ok {
        FAILED.set(FAILED.get() + 1);
        let tab = now(shell);
        println!("     url={} title={} answer={:?} tabs={} active={}", tab.url(), tab.title(), ANSWER.with(|a| a.borrow().clone()), shell.tabs.borrow().len(), now(shell).bar.is_key());
    }
    BEGAN.set(None);
    false
}
