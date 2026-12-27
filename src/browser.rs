//! One tab: a native window (macOS groups them into a tab bar) holding the
//! toolbar and a WebKit view. The same object is the delegate for all of them.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr;
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::*;

use crate::ui::{self, rect, Capsule, Choice, Floating, From, Icon, Suggestions, PLACE};
use crate::{address, app, blocker, downloads, pages, passwords, scheme, settings, store};

#[cfg(feature = "selftest")]
#[path = "selftest.rs"]
pub mod selftest;

pub const HOME: &str = "ferrite://home";
const OBSERVED: [&str; 8] =
    ["underPageBackgroundColor", "themeColor", "title", "URL", "loading", "estimatedProgress", "canGoBack", "canGoForward"];

pub struct Ivars {
    window: Retained<NSWindow>,
    web: Retained<WKWebView>,
    root: Retained<NSView>,
    card: Retained<NSView>,
    /// Where the next page comes in from, unless a swipe is already moving it.
    entrance: Cell<Option<From>>,
    fresh: Cell<bool>,
    tint: RefCell<Option<Retained<NSColor>>>,
    tint_turn: Rc<Cell<u32>>,
    capsule: Capsule,
    back: Retained<NSToolbarItem>,
    forward: Retained<NSToolbarItem>,
    new_tab: Retained<NSToolbarItem>,
    library: Retained<NSToolbarItem>,
    suggestions: Suggestions,
    find: Floating,
    find_field: Retained<NSTextField>,
    find_result: Retained<NSTextField>,
    passwords: passwords::Panel,
    toast: Floating,
    status: Retained<NSTextField>,
    private: bool,
    showing_error: Cell<bool>,
    /// When the page last crashed, and whether it still needs reloading.
    crashed: Cell<Option<Instant>>,
    needs_reload: Cell<bool>,
    last_url: RefCell<String>,
    /// A page from the last session that hasn't been looked at yet.
    waiting: RefCell<Option<store::Entry>>,
    /// Which ad-blocking rules this tab has; see `blocker::follow`.
    rules: Cell<u32>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Browser has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FerriteBrowser"]
    #[ivars = Ivars]
    pub struct Browser;

    unsafe impl NSObjectProtocol for Browser {}

    // Actions from the toolbar and the menu bar.
    impl Browser {
        #[unsafe(method(goToAddress:))]
        fn go_to_address(&self, _: Option<&AnyObject>) {
            let i = self.ivars();
            let typed = || address::resolve(&i.capsule.field.stringValue().to_string());
            if let Some(url) = i.suggestions.url(None).or_else(typed) {
                self.focus_page();
                self.load(&url);
            }
        }

        #[unsafe(method(pickSuggestion:))]
        fn pick_suggestion(&self, row: &NSButton) {
            if let Some(url) = self.ivars().suggestions.url(Some(row.tag() as usize)) {
                self.focus_page();
                self.load(&url);
            }
        }

        #[unsafe(method(addressFocused))]
        fn address_focused(&self) {
            let i = self.ivars();
            let typing = i.capsule.field.currentEditor().is_some();
            i.capsule.set_focused(typing);
            if typing {
                app::with_store(|s| s.prepare());
            }
        }

        #[unsafe(method(focusAddress:))]
        fn focus_address(&self, _: Option<&AnyObject>) {
            self.select_address();
        }

        #[unsafe(method(pageBack:))]
        fn page_back(&self, _: Option<&AnyObject>) {
            self.ivars().entrance.set(Some(From { x: -46.0, alpha: 0.3, ..PLACE }));
            unsafe { self.ivars().web.goBack() };
        }

        #[unsafe(method(pageForward:))]
        fn page_forward(&self, _: Option<&AnyObject>) {
            self.ivars().entrance.set(Some(From { x: 46.0, alpha: 0.3, ..PLACE }));
            unsafe { self.ivars().web.goForward() };
        }

        #[unsafe(method(pageReload:))]
        fn page_reload(&self, _: Option<&AnyObject>) {
            unsafe { self.ivars().web.reload() };
        }

        #[unsafe(method(reloadOrStop:))]
        fn reload_or_stop(&self, _: Option<&AnyObject>) {
            let web = &self.ivars().web;
            unsafe {
                if web.isLoading() {
                    web.stopLoading();
                } else {
                    web.reload();
                }
            }
        }

        #[unsafe(method(goHome:))]
        fn go_home(&self, _: Option<&AnyObject>) {
            self.load(&settings::home());
        }

        #[unsafe(method(showHistory:))]
        fn show_history(&self, _: Option<&AnyObject>) {
            self.load("ferrite://history");
        }

        #[unsafe(method(showBookmarks:))]
        fn show_bookmarks(&self, _: Option<&AnyObject>) {
            self.load("ferrite://bookmarks");
        }

        #[unsafe(method(toggleBookmark:))]
        fn toggle_bookmark(&self, _: Option<&AnyObject>) {
            let url = self.url();
            if !is_web(&url) {
                return self.say("Only web pages can be bookmarked.");
            }
            let added = app::with_store(|s| s.toggle_bookmark(&url, &self.title()));
            self.say(if added { "Bookmark added." } else { "Bookmark removed." });
            self.sync();
            if added {
                self.ivars().capsule.burst();
            }
        }

        #[unsafe(method(zoomPageIn:))]
        fn zoom_in(&self, _: Option<&AnyObject>) {
            self.zoom(Some(0.1));
        }

        #[unsafe(method(zoomPageOut:))]
        fn zoom_out(&self, _: Option<&AnyObject>) {
            self.zoom(Some(-0.1));
        }

        #[unsafe(method(zoomPageReset:))]
        fn zoom_reset(&self, _: Option<&AnyObject>) {
            self.zoom(None);
        }

        #[unsafe(method(showFind:))]
        fn show_find(&self, _: Option<&AnyObject>) {
            self.open_find();
        }

        #[unsafe(method(hideFind:))]
        fn hide_find(&self, _: Option<&AnyObject>) {
            self.close_find();
        }

        #[unsafe(method(findNext:))]
        fn find_next(&self, _: Option<&AnyObject>) {
            self.find(false);
        }

        #[unsafe(method(findPrevious:))]
        fn find_previous(&self, _: Option<&AnyObject>) {
            self.find(true);
        }

        #[unsafe(method(printPage:))]
        fn print_page(&self, _: Option<&AnyObject>) {
            self.print();
        }

        #[unsafe(method(savePageAsPDF:))]
        fn save_page(&self, _: Option<&AnyObject>) {
            let panel = NSSavePanel::savePanel(self.mtm());
            let title = self.title().replace(['/', ':'], "-");
            let title = if title.is_empty() { "Page".to_string() } else { title };
            panel.setNameFieldStringValue(&NSString::from_str(&format!("{title}.pdf")));
            if panel.runModal() == NSModalResponseOK {
                if let Some(path) = panel.URL().and_then(|u| u.path()) {
                    self.save_pdf(std::path::Path::new(&path.to_string()));
                }
            }
        }

        #[unsafe(method(pdfSaved:success:context:))]
        fn pdf_saved(&self, _: &NSPrintOperation, ok: Bool, _: *mut c_void) {
            // WebKit prints on a thread of its own, and calls this there.
            let ok = NSNumber::new_bool(ok.as_bool());
            unsafe {
                let _: () = msg_send![
                    self,
                    performSelectorOnMainThread: sel!(tellPDFSaved:),
                    withObject: &*ok,
                    waitUntilDone: false
                ];
            }
        }

        #[unsafe(method(wakeIfSeen))]
        fn wake_if_seen(&self) {
            self.wake();
        }

        #[unsafe(method(tellPDFSaved:))]
        fn tell_pdf_saved(&self, ok: &NSNumber) {
            self.say(if ok.boolValue() { "PDF saved." } else { "The PDF couldn't be saved." });
        }

        // WebKit asks for this when a page's own script prints.
        #[unsafe(method(_webView:printFrame:pdfFirstPageSize:completionHandler:))]
        fn script_print(&self, _w: &WKWebView, _f: &AnyObject, _size: NSSize, done: &DynBlock<dyn Fn()>) {
            self.print();
            done.call(());
        }

        #[unsafe(method(acceptPassword:))]
        fn accept_password(&self, _: Option<&AnyObject>) {
            if let Some(message) = self.ivars().passwords.accept(&self.ivars().web) {
                self.say(&message);
            }
        }

        #[unsafe(method(neverPassword:))]
        fn never_password(&self, _: Option<&AnyObject>) {
            self.ivars().passwords.never();
        }

        #[unsafe(method(dismissPassword:))]
        fn dismiss_password(&self, _: Option<&AnyObject>) {
            self.ivars().passwords.dismiss();
        }

        #[unsafe(method(selectTabNumber:))]
        fn select_tab_number(&self, item: &NSMenuItem) {
            let Some(tabs) = self.ivars().window.tabbedWindows() else { return };
            let count = tabs.count();
            // As in other browsers, 9 means the last tab.
            let index = if item.tag() == 9 { count.saturating_sub(1) } else { item.tag() as usize - 1 };
            if index < count {
                tabs.objectAtIndex(index).makeKeyAndOrderFront(None);
            }
        }

        // The "+" in the tab bar sends this.
        #[unsafe(method(newWindowForTab:))]
        fn new_window_for_tab(&self, _: Option<&AnyObject>) {
            Browser::open(&settings::home(), self.ivars().private, Some(self), true);
        }

        #[unsafe(method(clearStatus))]
        fn clear_status(&self) {
            self.ivars().toast.hide();
        }

        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(&self, key: Option<&NSString>, _o: Option<&AnyObject>, _c: Option<&AnyObject>, _x: *mut c_void) {
            let i = self.ivars();
            // Progress and colours change many times while a page loads.
            match key.map(|k| k.to_string()).as_deref() {
                Some("estimatedProgress") => return self.sync_progress(),
                Some("themeColor" | "underPageBackgroundColor") => return self.update_tint(),
                Some("title") if !i.private && !i.showing_error.get() => {
                    app::with_store(|s| s.retitle(&self.url(), &self.title()));
                    app::save_history_soon();
                }
                _ => {}
            }
            self.sync();
        }
    }

    unsafe impl NSWindowDelegate for Browser {
        #[unsafe(method(windowDidBecomeKey:))]
        fn became_key(&self, _: &NSNotification) {
            let i = self.ivars();
            // Coming back from another app isn't a change of tab.
            if app::tab_changed(&i.window) {
                let scale = if i.fresh.take() { 0.95 } else { 0.985 };
                ui::spring(&i.card, From { y: -(1.0 - scale) * 200.0, scale, alpha: 0.4, ..PLACE });
            }
            self.wake_soon();
            self.sync();
        }

        #[unsafe(method(windowDidChangeOcclusionState:))]
        fn seen(&self, _: &NSNotification) {
            self.wake_soon();
            self.recover();
        }

        #[unsafe(method(windowDidResize:))]
        fn resized(&self, _: &NSNotification) {
            self.ivars().suggestions.panel.hide();
        }

        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _: &NSNotification) {
            let i = self.ivars();
            unsafe {
                for key in OBSERVED {
                    i.web.removeObserver_forKeyPath(self, &NSString::from_str(key));
                }
                NSObject::cancelPreviousPerformRequestsWithTarget(self);
                i.web.stopLoading();
            }
            i.window.saveFrameUsingName(&NSString::from_str("main"));
            if !i.private {
                app::remember_closed(self.url());
            }
            // Outlives this call, because AppKit is still using the window.
            let _ = Retained::autorelease_ptr(self.retain());
            app::remove(self);
            app::save_tabs_soon();
            if app::tabs().iter().all(|t| !t.is_private()) {
                downloads::forget_private();
            }
        }
    }

    unsafe impl NSControlTextEditingDelegate for Browser {
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, control: &NSControl, _view: &NSTextView, command: Sel) -> bool {
            let escape = command == sel!(cancelOperation:);
            let list = &self.ivars().suggestions;
            if ptr::eq(control, &**self.ivars().find_field as *const NSControl) {
                if escape {
                    self.close_find();
                }
                return escape.into();
            }
            if list.panel.is_open() {
                let step = [(sel!(moveDown:), 1), (sel!(moveUp:), -1)].into_iter().find(|(s, _)| *s == command);
                if let Some((_, by)) = step {
                    list.step(by);
                } else if escape {
                    list.panel.hide();
                }
                return (escape || step.is_some()).into();
            }
            if escape {
                control.abortEditing();
                self.focus_page();
                self.sync();
            }
            escape.into()
        }

        #[unsafe(method(controlTextDidChange:))]
        fn text_changed(&self, note: &NSNotification) {
            if self.is_address(note) {
                self.suggest();
            }
        }

        #[unsafe(method(controlTextDidEndEditing:))]
        fn text_ended(&self, note: &NSNotification) {
            if self.is_address(note) {
                self.ivars().suggestions.panel.hide();
                // Re-focusing the field also ends the previous edit, so look
                // again once the change has settled.
                unsafe { self.performSelector_withObject_afterDelay(sel!(addressFocused), None, 0.0) };
            }
        }
    }

    unsafe impl NSTextFieldDelegate for Browser {}

    unsafe impl NSToolbarDelegate for Browser {
        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn toolbar_item(&self, _: &NSToolbar, id: &NSString, _insert: bool) -> Option<Retained<NSToolbarItem>> {
            let i = self.ivars();
            match id.to_string().as_str() {
                "back" => Some(i.back.clone()),
                "forward" => Some(i.forward.clone()),
                "newTab" => Some(i.new_tab.clone()),
                "library" => Some(i.library.clone()),
                "private" => {
                    let item = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(self.mtm()), id);
                    item.setTitle(ns_string!("Private"));
                    item.setToolTip(Some(ns_string!("Pages here stay out of your history")));
                    Some(item)
                }
                "address" => {
                    let item = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(self.mtm()), id);
                    item.setView(Some(&i.capsule.view));
                    item.setBordered(false);
                    item.setVisibilityPriority(NSToolbarItemVisibilityPriorityHigh);
                    Some(item)
                }
                _ => None,
            }
        }

        #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
        fn default_items(&self, _: &NSToolbar) -> Retained<NSArray<NSString>> {
            toolbar_ids(self.ivars().private)
        }

        #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
        fn allowed_items(&self, _: &NSToolbar) -> Retained<NSArray<NSString>> {
            toolbar_ids(self.ivars().private)
        }
    }

    unsafe impl WKNavigationDelegate for Browser {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_action(
            &self,
            _web: &WKWebView,
            action: &WKNavigationAction,
            decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            decide.call((self.policy(action),));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            _web: &WKWebView,
            response: &WKNavigationResponse,
            decide: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            let attachment = unsafe { response.response() }
                .downcast::<NSHTTPURLResponse>()
                .ok()
                .and_then(|r| r.valueForHTTPHeaderField(&NSString::from_str("Content-Disposition")))
                .map_or(false, |v| v.to_string().trim().to_ascii_lowercase().starts_with("attachment"));
            let policy = if attachment || !unsafe { response.canShowMIMEType() } {
                WKNavigationResponsePolicy::Download
            } else {
                WKNavigationResponsePolicy::Allow
            };
            decide.call((policy,));
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn committed(&self, web: &WKWebView, _nav: Option<&WKNavigation>) {
            self.ivars().passwords.page_changed();
            if let Some(from) = self.ivars().entrance.take() {
                ui::spring(web, from);
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _web: &WKWebView, _nav: Option<&WKNavigation>) {
            let url = self.url();
            if !self.ivars().showing_error.take() && !self.ivars().private && is_web(&url) {
                app::with_store(|s| s.visit(&url, &self.title()));
            }
            self.ivars().passwords.page_loaded(&self.ivars().web);
            self.sync();
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed(&self, web: &WKWebView, _nav: Option<&WKNavigation>, error: &NSError) {
            // Cancelled loads, and loads that turned into a download, are not errors.
            let domain = error.domain().to_string();
            if error.code() == -999 || (domain == "WebKitErrorDomain" && error.code() == 102) {
                return self.sync();
            }
            let failing = error
                .userInfo()
                .objectForKey(&NSString::from_str("NSErrorFailingURLKey"))
                .and_then(|v| v.downcast::<NSURL>().ok())
                .and_then(|u| u.absoluteString())
                .map(|s| s.to_string());
            let reason = error.localizedDescription().to_string();
            let Some(url) = failing.as_deref().and_then(ns_url) else {
                return self.say(&reason);
            };
            self.ivars().showing_error.set(true);
            let html = pages::error(&failing.unwrap_or_default(), &reason);
            unsafe {
                web.loadSimulatedRequest_responseHTMLString(
                    &NSURLRequest::requestWithURL(&url),
                    &NSString::from_str(&html),
                );
            }
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn crashed(&self, _web: &WKWebView) {
            let i = self.ivars();
            let before = i.crashed.replace(Some(Instant::now()));
            if before.map_or(false, |t| t.elapsed() < Duration::from_secs(60)) {
                return self.say("This page keeps crashing. Reload it to try again.");
            }
            i.needs_reload.set(true);
            self.recover();
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_download(&self, _w: &WKWebView, _a: &WKNavigationAction, d: &WKDownload) {
            downloads::begin(d, self.ivars().private);
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_download(&self, _w: &WKWebView, _r: &WKNavigationResponse, d: &WKDownload) {
            downloads::begin(d, self.ivars().private);
        }
    }

    unsafe impl WKUIDelegate for Browser {
        // target=_blank links, "Open in New Window" and window.open after a click.
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(
            &self,
            _web: &WKWebView,
            config: &WKWebViewConfiguration,
            _action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            let tab = Browser::create(new_web(config, None, self.mtm()).0, self.ivars().private, Some(self), true);
            Some(tab.ivars().web.clone())
        }

        #[unsafe(method(webViewDidClose:))]
        fn script_closed(&self, _web: &WKWebView) {
            self.ivars().window.close();
        }

        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_alert(&self, _w: &WKWebView, message: &NSString, frame: &WKFrameInfo, done: &DynBlock<dyn Fn()>) {
            self.dialog(frame, message, &["OK"], None);
            done.call(());
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_confirm(&self, _w: &WKWebView, message: &NSString, frame: &WKFrameInfo, done: &DynBlock<dyn Fn(Bool)>) {
            let ok = self.dialog(frame, message, &["OK", "Cancel"], None);
            done.call((Bool::new(ok),));
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn js_prompt(
            &self,
            _w: &WKWebView,
            message: &NSString,
            default: Option<&NSString>,
            frame: &WKFrameInfo,
            done: &DynBlock<dyn Fn(*mut NSString)>,
        ) {
            let field = NSTextField::textFieldWithString(default.unwrap_or(ns_string!("")), self.mtm());
            field.setFrame(rect(0.0, 0.0, 260.0, 24.0));
            if self.dialog(frame, message, &["OK", "Cancel"], Some(&field)) {
                let text = field.stringValue();
                done.call((Retained::as_ptr(&text).cast_mut(),));
            } else {
                done.call((ptr::null_mut(),));
            }
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn choose_files(
            &self,
            _w: &WKWebView,
            wanted: &WKOpenPanelParameters,
            _frame: &WKFrameInfo,
            done: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            let panel = NSOpenPanel::openPanel(self.mtm());
            unsafe {
                panel.setAllowsMultipleSelection(wanted.allowsMultipleSelection());
                panel.setCanChooseDirectories(wanted.allowsDirectories());
            }
            if panel.runModal() == NSModalResponseOK {
                let urls = panel.URLs();
                done.call((Retained::as_ptr(&urls).cast_mut(),));
            } else {
                done.call((ptr::null_mut(),));
            }
        }
    }
);

impl Browser {
    /// Opens `url` in a new tab next to `beside`, or in a new window without one.
    pub fn open(url: &str, private: bool, beside: Option<&Browser>, front: bool) {
        let mtm = MainThreadMarker::new().expect("UI runs on the main thread");
        // Tabs of one private window share a cookie store; others never see it.
        let config = match beside.filter(|b| b.ivars().private == private) {
            Some(b) => unsafe { b.ivars().web.configuration() },
            None => new_configuration(private, mtm),
        };
        let (web, started) = new_web(&config, Some(url), mtm);
        let tab = Browser::create(web, private, beside, front);
        if !started {
            tab.load(url);
        }
        // Ready for typing, whichever page new tabs show.
        if front && (url == HOME || url == settings::home()) {
            tab.select_address();
        }
    }

    /// Makes a tab for a page from the last session. It loads when first seen.
    /// `web` already has the page if that has been asked for.
    pub fn open_later(page: store::Entry, web: (Retained<WKWebView>, bool), beside: Option<&Browser>) -> Retained<Browser> {
        let (web, started) = web;
        let tab = Browser::create(web, false, beside, false);
        if !started {
            tab.ivars().waiting.replace(Some(page));
        }
        tab.sync();
        tab
    }

    /// macOS can report a tab as visible just before it counts as selected, so
    /// this looks again once that has settled.
    fn wake_soon(&self) {
        self.wake();
        if self.ivars().waiting.borrow().is_some() {
            unsafe { self.performSelector_withObject_afterDelay(sel!(wakeIfSeen), None, 0.1) };
        }
    }

    /// Loads the page of a tab that was waiting to be seen.
    pub fn wake(&self) {
        let i = self.ivars();
        if is_selected(&i.window) && !app::is_restoring() {
            let page = i.waiting.borrow().clone();
            if let Some(page) = page {
                self.load(&page.url);
            }
        }
    }

    fn create(
        web: Retained<WKWebView>,
        private: bool,
        beside: Option<&Browser>,
        front: bool,
    ) -> Retained<Browser> {
        let mtm = MainThreadMarker::new().expect("UI runs on the main thread");
        let this = Browser::alloc(mtm).set_ivars(build_views(web, private, mtm));
        // SAFETY: NSObject's init has this signature.
        let this: Retained<Browser> = unsafe { msg_send![super(this), init] };
        this.connect();

        let window = &this.ivars().window;
        app::add(this.clone());
        match beside {
            Some(b) => {
                let parent = &b.ivars().window;
                // Put it after the current tab, keeping that one selected if in the background.
                parent.addTabbedWindow_ordered(window, NSWindowOrderingMode::Above);
                if front {
                    window.makeKeyAndOrderFront(None);
                }
            }
            None => {
                if !window.setFrameUsingName(&NSString::from_str("main")) {
                    window.center();
                }
                // Otherwise macOS would add it to an existing window as a tab.
                window.setTabbingMode(NSWindowTabbingMode::Disallowed);
                window.makeKeyAndOrderFront(None);
                window.setTabbingMode(NSWindowTabbingMode::Preferred);
            }
        }
        this.focus_page();
        this.sync();
        this
    }

    fn connect(&self) {
        let i = self.ivars();
        // SAFETY: every selector is implemented above, and AppKit and WebKit
        // hold targets and delegates weakly. Observers are removed on close.
        unsafe {
            i.window.setDelegate(Some(ProtocolObject::from_ref(self)));
            i.web.setNavigationDelegate(Some(ProtocolObject::from_ref(self)));
            i.web.setUIDelegate(Some(ProtocolObject::from_ref(self)));
            for (control, action) in [
                (&**i.capsule.reload.button as &NSControl, sel!(reloadOrStop:)),
                (&**i.capsule.star.button, sel!(toggleBookmark:)),
                (&***i.capsule.field, sel!(goToAddress:)),
                (&**i.find_field, sel!(findNext:)),
            ] {
                control.setTarget(Some(self));
                control.setAction(Some(action));
            }
            for (item, action) in [(&i.back, sel!(pageBack:)), (&i.forward, sel!(pageForward:))] {
                item.setAutovalidates(false);
                item.setNavigational(true);
                item.setTarget(Some(self));
                item.setAction(Some(action));
            }
            i.new_tab.setAction(Some(sel!(newTab:)));
            for field in [&**i.capsule.field as &NSTextField, &i.find_field] {
                field.setDelegate(Some(ProtocolObject::from_ref(self)));
            }
            let bar = NSToolbar::initWithIdentifier(NSToolbar::alloc(self.mtm()), if i.private { ns_string!("private") } else { ns_string!("browser") });
            bar.setDelegate(Some(ProtocolObject::from_ref(self)));
            bar.setDisplayMode(NSToolbarDisplayMode::IconOnly);
            i.window.setToolbar(Some(&bar));
            for key in OBSERVED {
                i.web.addObserver_forKeyPath_options_context(
                    self,
                    &NSString::from_str(key),
                    NSKeyValueObservingOptions::empty(),
                    ptr::null_mut(),
                );
            }
        }
    }

    pub fn load(&self, url: &str) {
        let web = &self.ivars().web;
        self.ivars().waiting.take();
        let Some(target) = ns_url(url) else {
            return self.say("That address isn't valid.");
        };
        unsafe {
            if target.isFileURL() {
                let folder = target.URLByDeletingLastPathComponent().unwrap_or_else(|| target.clone());
                web.loadFileURL_allowingReadAccessToURL(&target, &folder);
            } else {
                web.loadRequest(&NSURLRequest::requestWithURL(&target));
            }
        }
    }

    fn policy(&self, action: &WKNavigationAction) -> WKNavigationActionPolicy {
        let request = unsafe { action.request() };
        let Some(url) = request.URL() else { return WKNavigationActionPolicy::Cancel };
        let text = url.absoluteString().map(|s| s.to_string()).unwrap_or_default();
        let kind = url.scheme().map(|s| s.to_string().to_ascii_lowercase()).unwrap_or_default();
        let clicked = unsafe { action.navigationType() } == WKNavigationType::LinkActivated;
        let main_frame = unsafe { action.targetFrame() }.map_or(true, |f| unsafe { f.isMainFrame() });

        // A back or forward we didn't start is a swipe, which moves by itself.
        let entrance = &self.ivars().entrance;
        if main_frame && entrance.get().is_none() && unsafe { action.navigationType() } != WKNavigationType::BackForward {
            entrance.set(Some(From { y: -16.0, scale: 0.992, alpha: 0.35, ..PLACE }));
        }

        match kind.as_str() {
            "http" | "https" | "file" => {}
            "about" | "data" | "blob" | "javascript" => return WKNavigationActionPolicy::Allow,
            // Built-in pages show history, so websites may not embed them.
            "ferrite" if main_frame && self.run_command(&text) => return WKNavigationActionPolicy::Cancel,
            "ferrite" if main_frame => return WKNavigationActionPolicy::Allow,
            "mailto" | "tel" | "facetime" | "sms" if clicked => {
                NSWorkspace::sharedWorkspace().openURL(&url);
                return WKNavigationActionPolicy::Cancel;
            }
            _ => {
                if clicked {
                    self.say(&format!("Ferrite can't open {kind}: links."));
                }
                return WKNavigationActionPolicy::Cancel;
            }
        }
        if unsafe { action.shouldPerformDownload() } {
            return WKNavigationActionPolicy::Download;
        }
        if main_frame && unsafe { action.targetFrame() }.is_some() {
            blocker::follow(&self.scripts(), &text, &self.ivars().rules, self.mtm());
        }
        let command = unsafe { action.modifierFlags() }.contains(NSEventModifierFlags::Command);
        let middle = unsafe { action.buttonNumber() } == 2;
        if clicked && (command || middle) {
            Browser::open(&text, self.ivars().private, Some(self), false);
            return WKNavigationActionPolicy::Cancel;
        }
        WKNavigationActionPolicy::Allow
    }

    /// Brings the toolbar and window title in line with the page.
    fn sync(&self) {
        app::save_tabs_soon();
        let i = self.ivars();
        let url = self.url();
        let title = self.title();
        let title = if title.is_empty() { "New Tab".to_string() } else { title };
        let title = if i.private { format!("{title} (Private)") } else { title };
        i.window.setTitle(&NSString::from_str(&title));

        // Don't overwrite an address that is being typed.
        if i.capsule.field.currentEditor().is_none() {
            i.capsule.set_url(if url == HOME || url == "about:blank" { "" } else { &url });
        }
        unsafe {
            i.back.setEnabled(i.web.canGoBack());
            i.forward.setEnabled(i.web.canGoForward());
        }
        self.sync_progress();
        self.update_tint();

        let star = &i.capsule.star;
        if app::with_store(|s| s.is_bookmarked(&url)) {
            star.show("star.fill", "Remove bookmark");
            star.tint(&NSColor::systemYellowColor());
        } else {
            star.show("star", "Add bookmark");
            star.tint(&NSColor::secondaryLabelColor());
        }
        star.view.setHidden(!is_web(&url));

        let secure = url.starts_with("https://") && unsafe { i.web.hasOnlySecureContent() };
        let (symbol, hint) = if secure {
            ("lock.fill", "Connection is encrypted")
        } else if is_web(&url) {
            ("exclamationmark.triangle", "Connection is not fully encrypted")
        } else {
            ("magnifyingglass", "Type an address or a search")
        };
        i.capsule.security.show(symbol, hint);
        i.capsule.security.view.setToolTip(Some(&NSString::from_str(hint)));
    }

    fn sync_progress(&self) {
        let i = self.ivars();
        let (loading, progress) = unsafe { (i.web.isLoading(), i.web.estimatedProgress()) };
        if loading {
            i.capsule.reload.show("xmark", "Stop");
        } else {
            i.capsule.reload.show("arrow.clockwise", "Reload");
        }
        i.capsule.set_progress(loading, progress);
    }

    /// Gives the window a little of the page's own colour.
    fn update_tint(&self) {
        let i = self.ivars();
        let color = RefCell::new(None);
        i.window.effectiveAppearance().performAsCurrentDrawingAppearance(&block2::StackBlock::new(|| {
            let space = NSColorSpace::sRGBColorSpace();
            // A colour the site chose counts for more than its background.
            let (page, amount) = match unsafe { i.web.themeColor() } {
                Some(color) => (color, 0.24),
                None => (unsafe { i.web.underPageBackgroundColor() }, 0.08),
            };
            let page = page.colorUsingColorSpace(&space);
            let base = NSColor::windowBackgroundColor().colorUsingColorSpace(&space);
            color.replace(base.zip(page).and_then(|(b, p)| b.blendedColorWithFraction_ofColor(amount, &p)));
        }));
        let Some(color) = color.into_inner() else { return };
        if i.tint.borrow().as_ref() != Some(&color) {
            ui::tint_window(&i.window, &color, &i.tint_turn);
            i.tint.replace(Some(color));
        }
    }

    fn is_address(&self, note: &NSNotification) -> bool {
        let field: *const AnyObject = (&***self.ivars().capsule.field as *const NSControl).cast();
        note.object().map_or(false, |o| ptr::eq(&*o, field))
    }

    /// Fills the list under the address bar from what's typed so far.
    fn suggest(&self) {
        let i = self.ivars();
        let typed = i.capsule.field.stringValue().to_string();
        let Some(url) = address::resolve(&typed) else { return i.suggestions.panel.hide() };
        let search = url == address::search(&typed);
        let mut choices = vec![Choice {
            symbol: if search { "magnifyingglass" } else { "globe" },
            title: typed.trim().to_string(),
            detail: if search { format!("Search {}", address::search_name()) } else { "Open address".into() },
            url: url.clone(),
        }];
        let same = |a: &str| store::bare(a).trim_end_matches('/') == store::bare(&url).trim_end_matches('/');
        let found = app::with_store(|s| s.suggest(&typed, 6));
        choices.extend(found.into_iter().filter(|s| !same(&s.url)).map(|s| {
            let short = store::bare(&s.url).trim_end_matches('/').to_string();
            Choice {
                symbol: if s.bookmark { "star.fill" } else { "clock" },
                title: if s.title.is_empty() { short.clone() } else { s.title },
                detail: short,
                url: s.url,
            }
        }));
        let capsule = &i.capsule.view;
        let at = capsule.convertRect_toView(capsule.bounds(), Some(&i.root));
        i.suggestions.show(choices, at.origin.x, i.root.frame().size.height, at.size.width, self);
    }

    fn zoom(&self, step: Option<f64>) {
        let web = &self.ivars().web;
        let level = step.map_or(1.0, |s| (unsafe { web.pageZoom() } + s).clamp(0.3, 3.0));
        unsafe { web.setPageZoom(level) };
        self.say(&format!("Zoom {:.0}%", level * 100.0));
    }

    fn find(&self, backwards: bool) {
        let i = self.ivars();
        let text = i.find_field.stringValue();
        if text.is_empty() {
            return self.open_find();
        }
        let label = i.find_result.clone();
        let done = RcBlock::new(move |result: ptr::NonNull<WKFindResult>| {
            // SAFETY: WebKit passes a valid result, on the main thread.
            let found = unsafe { result.as_ref().matchFound() };
            label.setStringValue(if found { ns_string!("") } else { ns_string!("No matches") });
        });
        unsafe {
            let options = WKFindConfiguration::new(self.mtm());
            options.setBackwards(backwards);
            i.web.findString_withConfiguration_completionHandler(&text, Some(&options), &done);
        }
    }

    /// Shows a short message at the bottom of the window.
    pub fn say(&self, message: &str) {
        let status = &self.ivars().status;
        status.setStringValue(&NSString::from_str(message));
        let page = self.ivars().root.frame().size;
        let width = (status.intrinsicContentSize().width.ceil() + 44.0).min(page.width - 40.0);
        status.setFrame(rect(18.0, 10.0, width - 36.0, 18.0));
        self.ivars().toast.show(rect((page.width - width) / 2.0, 22.0, width, 38.0));
        unsafe {
            NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(self, sel!(clearStatus), None);
            self.performSelector_withObject_afterDelay(sel!(clearStatus), None, 5.0);
        }
    }

    /// Shows a dialog from a page, naming the site. Returns true for the first button.
    fn dialog(&self, frame: &WKFrameInfo, message: &NSString, buttons: &[&str], input: Option<&NSTextField>) -> bool {
        let host = unsafe { frame.securityOrigin().host() }.to_string();
        let host = if host.is_empty() { "This page".to_string() } else { host };
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(&NSString::from_str(&format!("{host} says")));
        alert.setInformativeText(message);
        for name in buttons {
            alert.addButtonWithTitle(&NSString::from_str(name));
        }
        if let Some(field) = input {
            alert.setAccessoryView(Some(field));
            alert.window().setInitialFirstResponder(Some(field));
        }
        alert.runModal() == NSAlertFirstButtonReturn
    }

    /// Reloads a page that crashed, once it's on screen. macOS can end several
    /// hidden pages at once when memory is short, so those wait until needed.
    fn recover(&self) {
        let i = self.ivars();
        if i.needs_reload.get() && i.window.occlusionState().contains(NSWindowOcclusionState::Visible) {
            i.needs_reload.set(false);
            unsafe { i.web.reload() };
            self.say("This page crashed, so Ferrite reloaded it.");
        }
    }

    /// Follows a link that does something, if it's one of Ferrite's own.
    fn run_command(&self, url: &str) -> bool {
        downloads::act(url) || passwords::act(url, self.mtm()) || settings::act(url, self.mtm())
    }

    /// The panel that this opens can also save a PDF.
    fn print(&self) {
        let web = &self.ivars().web;
        unsafe {
            let job = web.printOperationWithPrintInfo(&NSPrintInfo::sharedPrintInfo());
            // WebKit leaves this view without a size, and then prints nothing.
            if let Some(view) = job.view() {
                view.setFrame(web.bounds());
            }
            job.runOperationModalForWindow_delegate_didRunSelector_contextInfo(&self.ivars().window, None, None, ptr::null_mut());
        }
    }

    fn save_pdf(&self, path: &std::path::Path) {
        let web = &self.ivars().web;
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        unsafe {
            let info = NSPrintInfo::sharedPrintInfo().copy();
            info.setJobDisposition(NSPrintSaveJob);
            info.dictionary().setObject_forKey(&url, ProtocolObject::from_ref(NSPrintJobSavingURL));
            let job = web.printOperationWithPrintInfo(&info);
            job.setShowsPrintPanel(false);
            job.setShowsProgressPanel(false);
            if let Some(view) = job.view() {
                view.setFrame(web.bounds());
            }
            job.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                &self.ivars().window,
                Some(self),
                Some(sel!(pdfSaved:success:context:)),
                ptr::null_mut(),
            );
        }
    }

    pub fn passwords(&self) -> &passwords::Panel {
        &self.ivars().passwords
    }

    pub fn shows(&self, web: &WKWebView) -> bool {
        ptr::eq(&*self.ivars().web, web)
    }

    pub fn reload(&self) {
        if self.ivars().waiting.borrow().is_some() {
            return;
        }
        unsafe { self.ivars().web.reload() };
    }

    pub fn run_script(&self, script: &str) {
        unsafe { self.ivars().web.evaluateJavaScript_completionHandler(&NSString::from_str(script), None) };
    }

    pub fn scripts(&self) -> Retained<WKUserContentController> {
        unsafe { self.ivars().web.configuration().userContentController() }
    }

    pub fn select_address(&self) {
        unsafe {
            self.ivars().capsule.field.selectText(None);
            // Selecting this way does not go through becomeFirstResponder.
            self.performSelector_withObject_afterDelay(sel!(addressFocused), None, 0.0);
        }
    }

    fn open_find(&self) {
        let page = self.ivars().root.frame().size;
        self.ivars().find.show(rect(page.width - 380.0, page.height - 60.0, 360.0, 44.0));
        unsafe { self.ivars().find_field.selectText(None) };
    }

    fn close_find(&self) {
        self.ivars().find.hide();
        self.focus_page();
    }

    fn focus_page(&self) {
        self.ivars().window.makeFirstResponder(Some(&self.ivars().web));
    }

    pub fn url(&self) -> String {
        if let Some(page) = &*self.ivars().waiting.borrow() {
            return page.url.clone();
        }
        let last = &self.ivars().last_url;
        // WebKit forgets the address when a page crashes. The tab shouldn't.
        if let Some(url) = unsafe { self.ivars().web.URL() }.and_then(|u| u.absoluteString()) {
            last.replace(url.to_string());
        }
        last.borrow().clone()
    }

    pub fn title(&self) -> String {
        if let Some(page) = &*self.ivars().waiting.borrow() {
            return page.title.clone();
        }
        unsafe { self.ivars().web.title() }.map(|s| s.to_string()).unwrap_or_default()
    }

    pub fn window(&self) -> &NSWindow {
        &self.ivars().window
    }

    pub fn is_private(&self) -> bool {
        self.ivars().private
    }
}

pub fn new_configuration(private: bool, mtm: MainThreadMarker) -> Retained<WKWebViewConfiguration> {
    unsafe {
        let config = WKWebViewConfiguration::new(mtm);
        if private {
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
        }
        // Without this, many sites treat the browser as unsupported.
        config.setApplicationNameForUserAgent(Some(ns_string!("Version/27.2 Safari/605.1.15")));
        let handler = scheme::Pages::new(mtm);
        config.setURLSchemeHandler_forURLScheme(Some(ProtocolObject::from_ref(&*handler)), ns_string!("ferrite"));
        let prefs = config.preferences();
        prefs.setElementFullscreenEnabled(true);
        // Blocks pop-ups that aren't the result of a click.
        prefs.setJavaScriptCanOpenWindowsAutomatically(false);
        config
    }
}

/// Makes a web view and, for a page on the web, asks for the page at once, so that
/// WebKit starts up while the window is being built. Says whether it did.
///
/// The answers can't arrive before the delegates are set, since they come through
/// the run loop.
pub fn new_web(config: &WKWebViewConfiguration, url: Option<&str>, mtm: MainThreadMarker) -> (Retained<WKWebView>, bool) {
    let frame = rect(0.0, 0.0, 1180.0, 800.0);
    unsafe {
        // Of its own, so that ads can be allowed in one tab and not another.
        let scripts = WKUserContentController::new(mtm);
        passwords::listen(&scripts, mtm);
        blocker::follow(&scripts, url.unwrap_or_default(), &Cell::new(0), mtm);
        config.setUserContentController(&scripts);
        let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, config);
        web.setAllowsBackForwardNavigationGestures(true);
        web.setAllowsMagnification(true);
        web.setInspectable(true);
        let target = url.filter(|u| is_web(u)).and_then(ns_url);
        if let Some(target) = &target {
            web.loadRequest(&NSURLRequest::requestWithURL(target));
        }
        (web, target.is_some())
    }
}

fn build_views(web: Retained<WKWebView>, private: bool, mtm: MainThreadMarker) -> Ivars {
    let frame = rect(0.0, 0.0, 1180.0, 800.0);
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    // SAFETY: the window is owned by us, so it must not release itself on close.
    let window = unsafe {
        let w = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        w.setReleasedWhenClosed(false);
        w
    };
    window.setMinSize(NSSize::new(480.0, 320.0));
    window.setTabbingMode(NSWindowTabbingMode::Preferred);
    window.setTabbingIdentifier(&NSString::from_str(if private { "private" } else { "normal" }));

    let root = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let card = ui::page_card(&web, rect(8.0, 8.0, frame.size.width - 16.0, frame.size.height - 10.0), mtm);
    root.addSubview(&card);

    let find = Floating::new(8.0, mtm);
    find.view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMinYMargin);
    find.view.setFrame(rect(0.0, 0.0, 360.0, 44.0));
    let find_field = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(16.0, 13.0, 160.0, 18.0));
    find_field.setPlaceholderString(Some(ns_string!("Find on page")));
    ui::plain_field(&find_field);
    let find_result = ui::label("", mtm);
    find_result.setTextColor(Some(&NSColor::secondaryLabelColor()));
    find_result.setFrame(rect(180.0, 13.0, 78.0, 18.0));
    find.body.addSubview(&find_field);
    find.body.addSubview(&find_result);
    for (n, (symbol, hint, action)) in [
        ("chevron.up", "Previous match", sel!(findPrevious:)),
        ("chevron.down", "Next match", sel!(findNext:)),
        ("xmark", "Close", sel!(hideFind:)),
    ]
    .into_iter()
    .enumerate()
    {
        let icon = Icon::new(symbol, hint, 28.0, mtm);
        icon.view.setFrameOrigin(NSPoint::new(262.0 + 30.0 * n as f64, 8.0));
        // No target: these travel up the responder chain to the window's delegate.
        unsafe { icon.button.setAction(Some(action)) };
        find.body.addSubview(&icon.view);
    }

    let toast = Floating::new(-10.0, mtm);
    toast.view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMaxXMargin);
    let status = ui::label("", mtm);
    status.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
    toast.body.addSubview(&status);

    let suggestions = Suggestions::new(mtm);
    let passwords = passwords::Panel::new(mtm);
    for floating in [&find, &passwords.strip, &toast, &suggestions.panel] {
        root.addSubview(&floating.view);
    }
    window.setToolbarStyle(NSWindowToolbarStyle::Unified);
    window.setTitlebarAppearsTransparent(true);
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setContentView(Some(&root));
    window.setInitialFirstResponder(Some(&web));

    Ivars {
        window,
        web,
        root,
        card,
        entrance: Cell::new(None),
        fresh: Cell::new(true),
        tint: RefCell::new(None),
        tint_turn: Rc::new(Cell::new(0)),
        capsule: Capsule::new(mtm),
        back: ui::toolbar_item("back", "chevron.left", "Back", mtm),
        forward: ui::toolbar_item("forward", "chevron.right", "Forward", mtm),
        new_tab: ui::toolbar_item("newTab", "plus", "New tab", mtm),
        library: ui::library_item(mtm),
        suggestions,
        find,
        find_field,
        find_result,
        passwords,
        toast,
        status,
        private,
        showing_error: Cell::new(false),
        crashed: Cell::new(None),
        needs_reload: Cell::new(false),
        last_url: RefCell::new(String::new()),
        waiting: RefCell::new(None),
        rules: Cell::new(0),
    }
}

fn toolbar_ids(private: bool) -> Retained<NSArray<NSString>> {
    let mut ids = vec!["back", "forward", "address", "newTab", "library"];
    if private {
        ids.insert(2, "private");
    }
    let ids: Vec<_> = ids.into_iter().map(NSString::from_str).collect();
    NSArray::from_retained_slice(&ids)
}

fn ns_url(text: &str) -> Option<Retained<NSURL>> {
    NSURL::URLWithString(&NSString::from_str(text))
}

/// Whether this is the tab its window is showing.
pub fn is_selected(window: &NSWindow) -> bool {
    window.tabGroup().and_then(|g| g.selectedWindow()).map_or(true, |w| ptr::eq(&*w, window))
}

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}
