//! The application: shared state, the menu bar, and starting and quitting.

use std::cell::RefCell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::WKWebsiteDataStore;

use crate::browser::{Browser, HOME};
use crate::store::Store;

// All UI code runs on the main thread, so its state can live there.
thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::open(Store::default_dir()));
    static TABS: RefCell<Vec<Retained<Browser>>> = const { RefCell::new(Vec::new()) };
    static FRONT: std::cell::Cell<*const NSWindow> = const { std::cell::Cell::new(std::ptr::null()) };
    static CLOSED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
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

fn current(mtm: MainThreadMarker) -> Option<Retained<Browser>> {
    let app = NSApplication::sharedApplication(mtm);
    let window = app.keyWindow().or_else(|| app.mainWindow())?;
    tabs().into_iter().find(|b| std::ptr::eq(b.window(), &*window))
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
            let mut urls: Vec<String> =
                std::env::args().skip(1).filter_map(|a| crate::address::resolve(&a)).collect();
            // A link opened from another app may already have made a window.
            if urls.is_empty() && tabs().is_empty() {
                urls = with_store(|s| s.session());
                if urls.is_empty() {
                    urls.push(HOME.into());
                }
            }
            for url in urls {
                let beside = tabs().last().cloned();
                Browser::open(&url, false, beside.as_deref(), true);
            }
            NSApplication::sharedApplication(self.mtm()).activate();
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
                Browser::open(HOME, false, None, true);
            }
            true
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn quitting(&self, _: &NSNotification) {
            let open: Vec<_> = tabs().into_iter().filter(|b| !b.is_private()).collect();
            if let Some(tab) = open.last() {
                tab.window().saveFrameUsingName(ns_string!("main"));
            }
            let urls: Vec<String> = open.iter().map(|b| b.url()).filter(|u| !u.is_empty()).collect();
            with_store(|s| s.save_session(&urls));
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
            Browser::open(HOME, private, beside.as_deref(), true);
        }

        #[unsafe(method(newBrowserWindow:))]
        fn new_window(&self, _: Option<&AnyObject>) {
            Browser::open(HOME, false, None, true);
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
        fn clear_data(&self, _: Option<&AnyObject>) {
            let alert = NSAlert::new(self.mtm());
            alert.setMessageText(ns_string!("Clear history and website data?"));
            alert.setInformativeText(ns_string!(
                "This deletes your history, cookies and cached files, and signs you out of websites. Bookmarks and downloads are kept. You can't undo this."
            ));
            alert.addButtonWithTitle(ns_string!("Clear"));
            alert.addButtonWithTitle(ns_string!("Cancel"));
            if alert.runModal() != NSAlertFirstButtonReturn {
                return;
            }
            with_store(|s| s.clear_history());
            CLOSED.with(|c| c.borrow_mut().clear());
            let tab = current(self.mtm());
            let done = RcBlock::new(move || {
                if let Some(tab) = &tab {
                    tab.say("History and website data cleared.");
                }
            });
            unsafe {
                WKWebsiteDataStore::defaultDataStore(self.mtm())
                    .removeDataOfTypes_modifiedSince_completionHandler(
                        &WKWebsiteDataStore::allWebsiteDataTypes(self.mtm()),
                        &NSDate::distantPast(),
                        &done,
                    );
            }
        }

        #[unsafe(method(toggleDarkMode:))]
        fn toggle_dark(&self, item: &NSMenuItem) {
            let settings = NSUserDefaults::standardUserDefaults();
            settings.setBool_forKey(!settings.boolForKey(light_key()), light_key());
            item.setState(apply_theme(self.mtm()));
        }

        #[unsafe(method(openDownloads:))]
        fn open_downloads(&self, _: Option<&AnyObject>) {
            let home = std::env::var("HOME").unwrap_or_default();
            let url = NSURL::fileURLWithPath(&NSString::from_str(&format!("{home}/Downloads")));
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }
);

/// Set when the user turns dark mode off. Unset at first, so dark is the default.
fn light_key() -> &'static NSString {
    ns_string!("LightMode")
}

/// Websites follow this too. Returns the state for the menu's tick.
fn apply_theme(mtm: MainThreadMarker) -> NSControlStateValue {
    let light = NSUserDefaults::standardUserDefaults().boolForKey(light_key());
    // SAFETY: AppKit always provides these names.
    let name = unsafe { if light { NSAppearanceNameAqua } else { NSAppearanceNameDarkAqua } };
    NSApplication::sharedApplication(mtm).setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    if light { NSControlStateValueOff } else { NSControlStateValueOn }
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    // SAFETY: NSObject's init has this signature.
    let delegate: Retained<Delegate> =
        unsafe { msg_send![super(Delegate::alloc(mtm).set_ivars(())), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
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
            ("Downloads", sel!(openDownloads:), ""),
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
                let item = unsafe {
                    menu.addItemWithTitle_action_keyEquivalent(
                        &NSString::from_str(name),
                        Some(action),
                        &NSString::from_str(key),
                    )
                };
                if action == sel!(toggleDarkMode:) {
                    item.setState(apply_theme(mtm));
                }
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
