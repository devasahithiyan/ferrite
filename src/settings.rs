//! The user's choices, and the ferrite://settings page that changes them.

use std::cell::RefCell;
use std::path::PathBuf;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::*;
use objc2_foundation::*;

use crate::browser::HOME;
use crate::store::{self, Entry, Store};
use crate::{address, app, blocker, downloads, import, lists, pages, passwords, updates};

pub const URL: &str = "ferrite://settings";
const SAVED: &str = "settings.tsv";
const GOOGLE: &str = "https://www.google.com/";

thread_local! {
    /// The name of each choice in `url`, and its value in `title`.
    static ALL: RefCell<Vec<Entry>> = RefCell::new(store::read(&Store::default_dir().join(SAVED)));
}

pub fn get(name: &str) -> Option<String> {
    ALL.with(|a| a.borrow().iter().find(|e| e.url == name).map(|e| e.title.clone()))
}

/// None goes back to the default.
pub fn set(name: &str, value: Option<&str>) {
    ALL.with(|a| {
        let mut all = a.borrow_mut();
        all.retain(|e| e.url != name);
        if let Some(value) = value {
            all.push(Entry { time: 0, url: name.into(), title: value.into() });
        }
        if let Err(e) = store::write(&Store::default_dir().join(SAVED), &all) {
            eprintln!("ferrite: cannot save {SAVED}: {e}");
        }
    });
}

/// For choices that are on unless turned off.
pub fn is_on(name: &str) -> bool {
    get(name).as_deref() != Some("off")
}

/// Puts the saved choices to use when Ferrite starts.
pub fn start() {
    let engine = get("search").and_then(|name| address::ENGINES.iter().position(|e| e.0 == name));
    address::set_engine(engine.unwrap_or(0));
}

/// The page for new tabs and windows. The self-test stays off the internet.
pub fn home() -> String {
    get("home").unwrap_or_else(|| if cfg!(feature = "selftest") { HOME } else { GOOGLE }.into())
}

/// The folder chosen for downloads, unless it has gone.
pub fn downloads_folder() -> Option<PathBuf> {
    get("downloads").map(PathBuf::from).filter(|p| p.is_dir())
}

fn is_default_browser() -> bool {
    let bundle = NSBundle::mainBundle().bundleURL();
    let url = NSURL::URLWithString(ns_string!("https://example.com"));
    let current = url.and_then(|u| NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&u));
    current.and_then(|c| c.path()) == bundle.path()
}

pub fn page() -> String {
    let link = |verb: &str, id: usize, text: &str| pages::command_link(URL, verb, id, &pages::escape(text));
    let row = |title: &str, detail: &str, links: String| {
        format!("<li><div><b>{title}</b><span>{}</span></div>{links}</li>", pages::escape(detail))
    };
    let switch = |on: bool, verb: &str| link(verb, 0, if on { "Turn off" } else { "Turn on" });
    let state = |on: bool| if on { "On" } else { "Off" };

    let engines: String = address::ENGINES
        .iter()
        .enumerate()
        .map(|(n, e)| if n == address::engine() { format!("<i>{}</i>", e.0) } else { link("search", n, e.0) })
        .collect();
    let home = home();
    let mut home_links = link("home", 0, "Change…");
    for (id, page, name) in [(1, HOME, "Use start page"), (2, GOOGLE, "Use Google")] {
        if home != page {
            home_links += &link("home", id, name);
        }
    }
    let default = is_default_browser();
    let browsing = [
        row("Search engine", "For words typed in the address bar", engines),
        row("Home page and new tabs", if home == HOME { "Ferrite's start page" } else { &home }, home_links),
        row("Downloads folder", &downloads::downloads_dir().to_string_lossy(), link("downloads", 0, "Change…")),
        row("Dark mode", state(app::is_dark()), switch(app::is_dark(), "dark")),
        row(
            "Default browser",
            if default { "Links in other apps open in Ferrite" } else { "Links in other apps open in another browser" },
            if default { String::new() } else { link("default", 0, "Use Ferrite") },
        ),
    ];
    let privacy = [
        row("Block ads", state(blocker::is_on()), switch(blocker::is_on(), "ads")),
        row("Ad lists", &lists::summary(), link("lists", 0, "Update now")),
        row("Saved passwords", "Kept in your Mac's Keychain", format!("<a href='{}'>Show</a>", passwords::URL)),
        row("History and website data", "Signs you out of websites", link("clear", 0, "Clear…")),
    ];
    let chrome = if import::chrome_file().is_some() { link("import", 0, "From Chrome") } else { String::new() };
    let bring = [
        row("Bookmarks", "Export them from the other browser as an HTML file", chrome + &link("import", 1, "Choose file…")),
        row("Passwords", "Export them from the other browser as a CSV file", link("import", 2, "Choose file…")),
    ];
    let on = is_on("updates");
    let get_it = format!("<a href='{}'>View on GitHub</a>", updates::PROJECT);
    let version = match updates::newer() {
        Some(v) => row(&format!("Ferrite {}", pages::escape(&v)), &format!("Available now. You have {}.", updates::CURRENT), get_it),
        None => row(&format!("Ferrite {}", updates::CURRENT), "", link("check", 0, "Check for updates")),
    };
    let about = [version, row("Check every day", if on { "Asks GitHub for the version number" } else { "Off" }, switch(on, "updates"))];

    let section = |title: &str, rows: &[String]| format!("<h2 class=later>{title}</h2><ul>{}</ul>", rows.concat());
    let body = format!(
        "<main class=rows><h1>Settings</h1>{}{}{}{}</main>",
        section("Browsing", &browsing),
        section("Privacy", &privacy),
        section("Bring over from another browser", &bring),
        section("Updates", &about)
    );
    pages::page("Settings", "plain", &body, "")
}

/// Does what a link on the settings page asks for. False if it isn't one.
pub fn act(url: &str, mtm: MainThreadMarker) -> bool {
    let Some((verb, id)) = pages::command(url, URL) else { return false };
    match (verb, id) {
        ("search", n) if n < address::ENGINES.len() => {
            address::set_engine(n);
            set("search", Some(address::ENGINES[n].0));
        }
        ("home", 0) => ask_home(mtm),
        ("home", 1) => set("home", Some(HOME)),
        ("home", _) => set("home", Some(GOOGLE)),
        ("downloads", _) => ask_folder(mtm),
        ("dark", _) => app::toggle_dark(mtm),
        ("default", _) => make_default(),
        ("ads", _) => blocker::toggle(),
        ("lists", _) => lists::update(true, mtm),
        ("clear", _) => app::clear_data(mtm),
        ("import", 0) => import::chrome_bookmarks(),
        ("import", 1) => import::bookmarks_file(mtm),
        ("import", _) => import::passwords_file(mtm),
        ("check", _) => updates::check(updates::SOURCE, true),
        ("updates", _) => set("updates", is_on("updates").then_some("off")),
        _ => {}
    }
    app::refresh(URL);
    true
}

fn ask_home(mtm: MainThreadMarker) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(ns_string!("Which page should be your home page?"));
    alert.setInformativeText(ns_string!("It opens with ⇧⌘H, and in new tabs and windows."));
    alert.addButtonWithTitle(ns_string!("Save"));
    alert.addButtonWithTitle(ns_string!("Cancel"));
    let field = NSTextField::textFieldWithString(&NSString::from_str(get("home").as_deref().unwrap_or("")), mtm);
    field.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(300.0, 24.0)));
    field.setPlaceholderString(Some(ns_string!("example.com")));
    alert.setAccessoryView(Some(&field));
    alert.window().setInitialFirstResponder(Some(&field));
    if alert.runModal() == NSAlertFirstButtonReturn && !set_home(&field.stringValue().to_string()) {
        app::say("That isn't a web address.");
    }
}

/// False if what was typed isn't an address.
pub fn set_home(typed: &str) -> bool {
    let url = address::resolve(typed).filter(|u| *u != address::search(typed));
    let ok = url.as_deref().map_or(false, |u| u.starts_with("http://") || u.starts_with("https://"));
    if ok {
        set("home", url.as_deref());
    }
    ok
}

fn ask_folder(mtm: MainThreadMarker) {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setCanCreateDirectories(true);
    panel.setPrompt(Some(ns_string!("Choose")));
    if panel.runModal() == NSModalResponseOK {
        let path = panel.URLs().firstObject().and_then(|u| u.path());
        set("downloads", path.map(|p| p.to_string()).as_deref());
    }
}

/// macOS asks the user to confirm.
fn make_default() {
    let app_url = NSBundle::mainBundle().bundleURL();
    // Called on another thread, so it only passes the news on.
    let done = RcBlock::new(|_: *mut NSError| {
        let show = RcBlock::new(|| app::refresh(URL));
        unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&show) };
    });
    // macOS treats http and https as one choice.
    NSWorkspace::sharedWorkspace().setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
        &app_url,
        ns_string!("http"),
        Some(&done),
    );
}
