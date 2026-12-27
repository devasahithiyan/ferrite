//! The application: shared state, the menu bar, and starting and quitting.

use std::cell::{Cell, RefCell};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::WKWebsiteDataStore;

use crate::browser::{self, Browser, HOME};
use crate::store::{self, Entry, Store};
use crate::{blocker, downloads, passwords, settings, updates};

// All UI code runs on the main thread, so its state can live there.
thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::open(Store::default_dir()));
    static TABS: RefCell<Vec<Retained<Browser>>> = const { RefCell::new(Vec::new()) };
    static FRONT: Cell<*const NSWindow> = const { Cell::new(std::ptr::null()) };
    static CLOSED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static RESTORING: Cell<bool> = const { Cell::new(false) };
    static HISTORY_DUE: Cell<bool> = const { Cell::new(false) };
    static SAVED: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    /// Whether the open tabs are about to be saved. Starts true, so that nothing
    /// is saved until the last session has been opened again.
    static SAVING: Cell<bool> = const { Cell::new(true) };
}

/// Don't call into AppKit from `f`: it may call back and borrow the store again.
pub fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    STORE.with(|s| f(&mut s.borrow_mut()))
}

pub fn add(tab: Retained<Browser>) {
    TABS.with(|t| t.borrow_mut().push(tab));
}

pub fn remove(tab: &Browser) {
    // Dropped after the borrow ends.
    let _gone = TABS.with(|t| {
        let mut tabs = t.borrow_mut();
        let at = tabs.iter().position(|b| std::ptr::eq(&**b, tab));
        at.map(|at| tabs.remove(at))
    });
}

/// Notes the window now in front. False if it already was.
pub fn tab_changed(window: &NSWindow) -> bool {
    FRONT.with(|f| !std::ptr::eq(f.replace(window), window))
}

pub fn remember_closed(url: String) {
    if !url.is_empty() && url != HOME {
        CLOSED.with(|c| c.borrow_mut().push(url));
    }
}

pub fn tabs() -> Vec<Retained<Browser>> {
    TABS.with(|t| t.borrow().clone())
}

/// Saves the open tabs in a second, so a crash loses nothing. Loading a page
/// changes its address several times, and this turns those into one save.
pub fn save_tabs_soon() {
    if !SAVING.with(|s| s.replace(true)) {
        save_tabs_later();
    }
}

fn save_tabs_later() {
    let save = RcBlock::new(|_: std::ptr::NonNull<NSTimer>| {
        SAVING.with(|s| s.set(false));
        save_tabs();
    });
    // SAFETY: the block is only called on this thread.
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(1.0, false, &save) };
}

fn save_tabs() {
    let front = MainThreadMarker::new().and_then(current);
    let page = |b: &Retained<Browser>| {
        let is_front = front.as_ref().map_or(false, |f| std::ptr::eq(&**f, &**b));
        Entry { time: u64::from(is_front), ..store::entry(&b.url(), &b.title()) }
    };
    let open: Vec<Entry> = tabs().iter().filter(|b| !b.is_private()).map(page).filter(|e| !e.url.is_empty()).collect();
    let same = |old: &Vec<Entry>| {
        // A title that keeps changing isn't worth a save, but the first one is.
        let kept = |a: &Entry, b: &Entry| a.url == b.url && a.time == b.time && (!a.title.is_empty() || b.title.is_empty());
        old.len() == open.len() && old.iter().zip(&open).all(|(a, b)| kept(a, b))
    };
    if !SAVED.with(|s| same(&s.borrow())) {
        with_store(|s| s.save_session(&open));
        SAVED.with(|s| s.replace(open));
    }
}

/// Saves changed titles together, a few seconds later.
pub fn save_history_soon() {
    if !HISTORY_DUE.with(|d| d.replace(true)) {
        let save = RcBlock::new(|_: std::ptr::NonNull<NSTimer>| {
            HISTORY_DUE.with(|d| d.set(false));
            with_store(|s| s.flush());
        });
        // SAFETY: the block is only called on this thread.
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(5.0, false, &save) };
    }
}

/// While tabs are being put back, none of them should start loading.
pub fn is_restoring() -> bool {
    RESTORING.with(|r| r.get())
}

/// Puts back the tabs of the last session. Only the one in front loads now.
pub fn restore(pages: Vec<Entry>) {
    RESTORING.with(|r| r.set(true));
    let front = pages.iter().enumerate().max_by_key(|(n, p)| (p.time, *n)).map_or(0, |(n, _)| n);
    let mtm = MainThreadMarker::new().expect("UI runs on the main thread");
    let config = browser::new_configuration(false, mtm);
    let mut first = pages.get(front).map(|p| browser::new_web(&config, Some(&p.url), mtm));
    let mut opened: Vec<Retained<Browser>> = Vec::new();
    for (n, page) in pages.into_iter().enumerate() {
        let web = (if n == front { first.take() } else { None }).unwrap_or_else(|| browser::new_web(&config, None, mtm));
        let tab = Browser::open_later(page, web, opened.last().map(|b| &**b));
        opened.push(tab);
    }
    RESTORING.with(|r| r.set(false));
    if let Some(tab) = opened.get(front) {
        tab.window().makeKeyAndOrderFront(None);
        tab.wake();
        if tab.url() == settings::home() {
            tab.select_address();
        }
    }
}

/// Opens the addresses given on the command line, or the last session.
fn open_first_tabs(mtm: MainThreadMarker) {
    let mut urls: Vec<String> = std::env::args().skip(1).filter_map(|a| crate::address::resolve(&a)).collect();
    // A link opened from another app may already have made a window.
    if urls.is_empty() && tabs().is_empty() {
        match with_store(|s| s.session()) {
            pages if pages.is_empty() => urls.push(settings::home()),
            pages => restore(pages),
        }
    }
    for url in urls {
        let beside = tabs().last().cloned();
        Browser::open(&url, false, beside.as_deref(), true);
    }
    NSApplication::sharedApplication(mtm).activate();
    save_tabs_later();
    updates::start();
}

/// Loads a built-in page again wherever it's open.
pub fn refresh(url: &str) {
    for tab in tabs().iter().filter(|t| t.url().starts_with(url)) {
        tab.reload();
    }
}

/// Shows a short message in the front tab.
pub fn say(message: &str) {
    if let Some(tab) = MainThreadMarker::new().and_then(current) {
        tab.say(message);
    }
}

/// The tab in front, even while a panel or another app is in use.
pub fn current(mtm: MainThreadMarker) -> Option<Retained<Browser>> {
    let app = NSApplication::sharedApplication(mtm);
    let tabs = tabs();
    // Front to back. macOS can call a tab visible when another one is selected.
    let showing = app.orderedWindows().to_vec().into_iter().filter(|w| w.isVisible() && browser::is_selected(w));
    let mut windows = app.keyWindow().into_iter().chain(app.mainWindow()).chain(showing);
    windows.find_map(|w| tabs.iter().find(|b| std::ptr::eq(b.window(), &*w)).cloned())
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Delegate has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FerriteApp"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _: &NSNotification) {
            settings::start();
            // The ad blocker comes first, so it covers the first page too.
            let mtm = self.mtm();
            blocker::update(mtm, move || open_first_tabs(mtm));
        }

        // Links clicked in other apps, if Ferrite is the default browser.
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _: &NSApplication, urls: &NSArray<NSURL>) {
            for url in urls {
                if let Some(text) = url.absoluteString() {
                    let beside = tabs().into_iter().rev().find(|b| !b.is_private());
                    Browser::open(&text.to_string(), false, beside.as_deref(), true);
                }
            }
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _: &NSApplication, visible: bool) -> bool {
            if !visible && tabs().is_empty() {
                Browser::open(&settings::home(), false, None, true);
            }
            true
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn quitting(&self, _: &NSNotification) {
            if let Some(tab) = tabs().iter().rev().find(|b| !b.is_private()) {
                tab.window().saveFrameUsingName(ns_string!("main"));
            }
            // With the titles they have now.
            SAVED.with(|s| s.borrow_mut().clear());
            save_tabs();
            with_store(|s| s.flush());
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_quit(&self, _: &NSApplication) -> NSApplicationTerminateReply {
            let running = downloads::running();
            if running == 0 {
                return NSApplicationTerminateReply::TerminateNow;
            }
            let alert = NSAlert::new(self.mtm());
            alert.setMessageText(ns_string!("Quit and stop downloading?"));
            alert.setInformativeText(&NSString::from_str(&match running {
                1 => "A file is still downloading. You'd have to start it again.".to_string(),
                n => format!("{n} files are still downloading. You'd have to start them again."),
            }));
            alert.addButtonWithTitle(ns_string!("Keep Downloading"));
            alert.addButtonWithTitle(ns_string!("Quit"));
            if alert.runModal() == NSAlertFirstButtonReturn {
                NSApplicationTerminateReply::TerminateCancel
            } else {
                NSApplicationTerminateReply::TerminateNow
            }
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn secure_state(&self, _: &NSApplication) -> bool {
            true
        }
    }

    impl Delegate {
        #[unsafe(method(newTab:))]
        fn new_tab(&self, _: Option<&AnyObject>) {
            let beside = current(self.mtm());
            let private = beside.as_ref().map_or(false, |b| b.is_private());
            Browser::open(&settings::home(), private, beside.as_deref(), true);
        }

        #[unsafe(method(newBrowserWindow:))]
        fn new_window(&self, _: Option<&AnyObject>) {
            Browser::open(&settings::home(), false, None, true);
        }

        #[unsafe(method(newPrivateWindow:))]
        fn new_private_window(&self, _: Option<&AnyObject>) {
            Browser::open(HOME, true, None, true);
        }

        #[unsafe(method(reopenTab:))]
        fn reopen_tab(&self, _: Option<&AnyObject>) {
            if let Some(url) = CLOSED.with(|c| c.borrow_mut().pop()) {
                let beside = current(self.mtm()).filter(|b| !b.is_private());
                Browser::open(&url, false, beside.as_deref(), true);
            }
        }

        #[unsafe(method(clearBrowsingData:))]
        fn clear_browsing_data(&self, _: Option<&AnyObject>) {
            clear_data(self.mtm());
        }

        #[unsafe(method(toggleDarkMode:))]
        fn toggle_dark_mode(&self, _: Option<&AnyObject>) {
            toggle_dark(self.mtm());
            refresh(settings::URL);
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _: Option<&AnyObject>) {
            open_page(settings::URL, self.mtm());
        }

        #[unsafe(method(openDownloads:))]
        fn open_downloads(&self, _: Option<&AnyObject>) {
            open_page(downloads::URL, self.mtm());
        }

        #[unsafe(method(openPasswords:))]
        fn open_passwords(&self, _: Option<&AnyObject>) {
            open_page(passwords::URL, self.mtm());
        }

        #[unsafe(method(toggleBlocker:))]
        fn toggle_blocker(&self, _: Option<&AnyObject>) {
            let tab = current(self.mtm());
            blocker::toggle(self.mtm(), move || {
                if let Some(tab) = &tab {
                    tab.reload();
                    refresh(settings::URL);
                    tab.say(if blocker::is_on() { "Blocking ads." } else { "Ad blocking is off." });
                }
            });
        }

        #[unsafe(method(toggleAdsHere:))]
        fn toggle_ads_here(&self, _: Option<&AnyObject>) {
            let Some(tab) = current(self.mtm()) else { return };
            let Some(site) = blocker::site(&tab.url()) else { return };
            blocker::toggle_site(&site.clone(), tab.is_private(), self.mtm(), move || {
                tab.reload();
                let allowed = blocker::is_allowed(&site);
                tab.say(&format!("{} ads on {site}.", if allowed { "Allowing" } else { "Blocking" }));
            });
        }

        // Called for each of this object's menu items as its menu opens.
        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            let tick = |on: bool| item.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
            let action = item.action();
            if action == Some(sel!(toggleDarkMode:)) {
                tick(is_dark());
            } else if action == Some(sel!(toggleBlocker:)) {
                tick(blocker::is_on());
            } else if action == Some(sel!(toggleAdsHere:)) {
                let site = current(self.mtm()).and_then(|t| blocker::site(&t.url()));
                tick(site.as_deref().map_or(false, blocker::is_allowed));
                return (blocker::is_on() && site.is_some()).into();
            }
            true
        }
    }
);

/// Asks first.
pub fn clear_data(mtm: MainThreadMarker) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(ns_string!("Clear history and website data?"));
    alert.setInformativeText(ns_string!(
        "This deletes your history, cookies and cached files, and signs you out of websites. It also empties the downloads list. Bookmarks, saved passwords and downloaded files are kept. You can't undo this."
    ));
    alert.addButtonWithTitle(ns_string!("Clear"));
    alert.addButtonWithTitle(ns_string!("Cancel"));
    if alert.runModal() != NSAlertFirstButtonReturn {
        return;
    }
    with_store(|s| s.clear_history());
    CLOSED.with(|c| c.borrow_mut().clear());
    downloads::clear();
    let tab = current(mtm);
    let done = RcBlock::new(move || {
        if let Some(tab) = &tab {
            tab.say("History and website data cleared.");
        }
    });
    unsafe {
        WKWebsiteDataStore::defaultDataStore(mtm)
            .removeDataOfTypes_modifiedSince_completionHandler(
                &WKWebsiteDataStore::allWebsiteDataTypes(mtm),
                &NSDate::distantPast(),
                &done,
            );
    }
}

/// Shows a built-in page in the front tab, or in a new window without one.
fn open_page(url: &str, mtm: MainThreadMarker) {
    match current(mtm) {
        Some(tab) => tab.load(url),
        None => Browser::open(url, false, None, true),
    }
}

/// Set when the user turns dark mode off. Unset at first, so dark is the default.
fn light_key() -> &'static NSString {
    ns_string!("LightMode")
}

pub fn is_dark() -> bool {
    !NSUserDefaults::standardUserDefaults().boolForKey(light_key())
}

pub fn toggle_dark(mtm: MainThreadMarker) {
    NSUserDefaults::standardUserDefaults().setBool_forKey(is_dark(), light_key());
    apply_theme(mtm);
}

/// Websites follow this too.
fn apply_theme(mtm: MainThreadMarker) {
    let light = !is_dark();
    // SAFETY: AppKit always provides these names.
    let name = unsafe { if light { NSAppearanceNameAqua } else { NSAppearanceNameDarkAqua } };
    NSApplication::sharedApplication(mtm).setAppearance(NSAppearance::appearanceNamed(name).as_deref());
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    // SAFETY: NSObject's init has this signature.
    let delegate: Retained<Delegate> =
        unsafe { msg_send![super(Delegate::alloc(mtm).set_ivars(())), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    apply_theme(mtm);
    build_menus(&app, mtm);
    #[cfg(feature = "selftest")]
    crate::browser::selftest::start();
    app.run();
}

type Item = (&'static str, Sel, &'static str);
const LINE: &str = "-";

fn build_menus(app: &NSApplication, mtm: MainThreadMarker) {
    // An upper-case key means Shift is held too.
    let line: Item = (LINE, sel!(self), "");
    let menus: [(&str, Vec<Item>); 7] = [
        ("Ferrite", vec![
            ("About Ferrite", sel!(orderFrontStandardAboutPanel:), ""),
            line,
            ("Settings…", sel!(openSettings:), ","),
            ("Passwords", sel!(openPasswords:), ""),
            ("Clear Browsing Data…", sel!(clearBrowsingData:), ""),
            line,
            ("Hide Ferrite", sel!(hide:), "h"),
            ("Show All", sel!(unhideAllApplications:), ""),
            line,
            ("Quit Ferrite", sel!(terminate:), "q"),
        ]),
        ("File", vec![
            ("New Tab", sel!(newTab:), "t"),
            ("New Window", sel!(newBrowserWindow:), "n"),
            ("New Private Window", sel!(newPrivateWindow:), "N"),
            ("Reopen Closed Tab", sel!(reopenTab:), "T"),
            ("Open Address…", sel!(focusAddress:), "l"),
            line,
            ("Print…", sel!(printPage:), "p"),
            ("Save as PDF…", sel!(savePageAsPDF:), ""),
            line,
            ("Show Downloads", sel!(openDownloads:), "J"),
            line,
            ("Close Tab", sel!(performClose:), "w"),
        ]),
        ("Edit", vec![
            ("Undo", sel!(undo:), "z"),
            ("Redo", sel!(redo:), "Z"),
            line,
            ("Cut", sel!(cut:), "x"),
            ("Copy", sel!(copy:), "c"),
            ("Paste", sel!(paste:), "v"),
            ("Select All", sel!(selectAll:), "a"),
            line,
            ("Find…", sel!(showFind:), "f"),
            ("Find Next", sel!(findNext:), "g"),
            ("Find Previous", sel!(findPrevious:), "G"),
        ]),
        ("View", vec![
            ("Reload", sel!(pageReload:), "r"),
            line,
            ("Zoom In", sel!(zoomPageIn:), "+"),
            ("Zoom Out", sel!(zoomPageOut:), "-"),
            ("Actual Size", sel!(zoomPageReset:), "0"),
            line,
            ("Block Ads", sel!(toggleBlocker:), ""),
            ("Allow Ads on This Site", sel!(toggleAdsHere:), ""),
            line,
            ("Dark Mode", sel!(toggleDarkMode:), ""),
            ("Enter Full Screen", sel!(toggleFullScreen:), ""),
        ]),
        ("History", vec![
            ("Back", sel!(pageBack:), "["),
            ("Forward", sel!(pageForward:), "]"),
            ("Home", sel!(goHome:), "H"),
            line,
            ("Show History", sel!(showHistory:), "y"),
        ]),
        ("Bookmarks", vec![
            ("Bookmark This Page", sel!(toggleBookmark:), "d"),
            ("Show Bookmarks", sel!(showBookmarks:), "B"),
        ]),
        ("Window", vec![
            ("Minimize", sel!(performMiniaturize:), "m"),
            ("Zoom", sel!(performZoom:), ""),
            line,
        ]),
    ];

    let bar = NSMenu::new(mtm);
    for (title, items) in menus {
        let title_ns = NSString::from_str(title);
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title_ns);
        for (name, action, key) in items {
            if name == LINE {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
            } else {
                // SAFETY: each action takes one sender argument.
                unsafe {
                    menu.addItemWithTitle_action_keyEquivalent(
                        &NSString::from_str(name),
                        Some(action),
                        &NSString::from_str(key),
                    )
                };
            }
        }
        if title == "Window" {
            for n in 1..=9 {
                let name = if n == 9 { "Last Tab".to_string() } else { format!("Tab {n}") };
                // SAFETY: selectTabNumber: takes the menu item as its sender.
                let item = unsafe {
                    menu.addItemWithTitle_action_keyEquivalent(
                        &NSString::from_str(&name),
                        Some(sel!(selectTabNumber:)),
                        &NSString::from_str(&n.to_string()),
                    )
                };
                item.setTag(n);
            }
            app.setWindowsMenu(Some(&menu));
        }
        let holder = NSMenuItem::new(mtm);
        bar.addItem(&holder);
        bar.setSubmenu_forItem(Some(&menu), &holder);
    }
    app.setMainMenu(Some(&bar));
}
