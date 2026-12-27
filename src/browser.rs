//! One tab: a native window (macOS groups them into a tab bar) holding the
//! toolbar and a WebKit view. The same object is the delegate for all of them.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::*;

use crate::{address, app, pages, scheme};

#[cfg(feature = "selftest")]
#[path = "selftest.rs"]
pub mod selftest;

pub const HOME: &str = "ferrite://home";
const OBSERVED: [&str; 6] =
    ["title", "URL", "loading", "estimatedProgress", "canGoBack", "canGoForward"];

pub struct Ivars {
    window: Retained<NSWindow>,
    web: Retained<WKWebView>,
    address: Retained<NSTextField>,
    security: Retained<NSImageView>,
    back: Retained<NSButton>,
    forward: Retained<NSButton>,
    reload: Retained<NSButton>,
    star: Retained<NSButton>,
    progress: Retained<NSBox>,
    find_bar: Retained<NSStackView>,
    find_field: Retained<NSTextField>,
    find_result: Retained<NSTextField>,
    status: Retained<NSTextField>,
    private: bool,
    showing_error: Cell<bool>,
    /// Where each running download is being saved.
    downloads: RefCell<Vec<(Retained<WKDownload>, PathBuf)>>,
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
            let text = self.ivars().address.stringValue().to_string();
            if let Some(url) = address::resolve(&text) {
                self.focus_page();
                self.load(&url);
            }
        }

        #[unsafe(method(focusAddress:))]
        fn focus_address(&self, _: Option<&AnyObject>) {
            self.select_address();
        }

        #[unsafe(method(pageBack:))]
        fn page_back(&self, _: Option<&AnyObject>) {
            unsafe { self.ivars().web.goBack() };
        }

        #[unsafe(method(pageForward:))]
        fn page_forward(&self, _: Option<&AnyObject>) {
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
            self.load(HOME);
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
            Browser::open(HOME, self.ivars().private, Some(self), true);
        }

        #[unsafe(method(clearStatus))]
        fn clear_status(&self) {
            self.ivars().status.setHidden(true);
        }

        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(&self, key: Option<&NSString>, _o: Option<&AnyObject>, _c: Option<&AnyObject>, _x: *mut c_void) {
            let i = self.ivars();
            if key.map_or(false, |k| k.to_string() == "title") && !i.private && !i.showing_error.get() {
                app::with_store(|s| s.retitle(&self.url(), &self.title()));
            }
            self.sync();
        }
    }

    unsafe impl NSWindowDelegate for Browser {
        #[unsafe(method(windowDidBecomeKey:))]
        fn became_key(&self, _: &NSNotification) {
            self.sync();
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
        }
    }

    unsafe impl NSControlTextEditingDelegate for Browser {
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, control: &NSControl, _view: &NSTextView, command: Sel) -> bool {
            let escape = command == sel!(cancelOperation:);
            if escape && ptr::eq(control, &**self.ivars().find_field as *const NSControl) {
                self.close_find();
            } else if escape {
                control.abortEditing();
                self.focus_page();
                self.sync();
            }
            escape
        }
    }

    unsafe impl NSTextFieldDelegate for Browser {}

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

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _web: &WKWebView, _nav: Option<&WKNavigation>) {
            let url = self.url();
            if !self.ivars().showing_error.take() && !self.ivars().private && is_web(&url) {
                app::with_store(|s| s.visit(&url, &self.title()));
            }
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
            self.say("This page stopped working. Reload it to try again.");
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_download(&self, _w: &WKWebView, _a: &WKNavigationAction, d: &WKDownload) {
            unsafe { d.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_download(&self, _w: &WKWebView, _r: &WKNavigationResponse, d: &WKDownload) {
            unsafe { d.setDelegate(Some(ProtocolObject::from_ref(self))) };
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
            let tab = Browser::create(config, self.ivars().private, Some(self), true);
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

    unsafe impl WKDownloadDelegate for Browser {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn download_destination(
            &self,
            download: &WKDownload,
            _response: &NSURLResponse,
            name: &NSString,
            done: &DynBlock<dyn Fn(*mut NSURL)>,
        ) {
            let path = free_path(downloads_dir(), &name.to_string());
            self.say(&format!("Downloading {}…", file_name(&path)));
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            self.ivars().downloads.borrow_mut().push((download.retain(), path));
            done.call((Retained::as_ptr(&url).cast_mut(),));
        }

        #[unsafe(method(downloadDidFinish:))]
        fn download_finished(&self, download: &WKDownload) {
            if let Some(path) = self.end_download(download) {
                self.say(&format!("Saved {} to Downloads.", file_name(&path)));
            }
        }

        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn download_failed(&self, download: &WKDownload, error: &NSError, _resume: Option<&NSData>) {
            self.end_download(download);
            self.say(&format!("Download failed: {}", error.localizedDescription()));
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
        let tab = Browser::create(&config, private, beside, front);
        tab.load(url);
        if front && url == HOME {
            tab.select_address();
        }
    }

    fn create(
        config: &WKWebViewConfiguration,
        private: bool,
        beside: Option<&Browser>,
        front: bool,
    ) -> Retained<Browser> {
        let mtm = MainThreadMarker::new().expect("UI runs on the main thread");
        let this = Browser::alloc(mtm).set_ivars(build_views(config, private, mtm));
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
                (&**i.back as &NSControl, sel!(pageBack:)),
                (&**i.forward, sel!(pageForward:)),
                (&**i.reload, sel!(reloadOrStop:)),
                (&**i.star, sel!(toggleBookmark:)),
                (&**i.address, sel!(goToAddress:)),
                (&**i.find_field, sel!(findNext:)),
            ] {
                control.setTarget(Some(self));
                control.setAction(Some(action));
            }
            for field in [&i.address, &i.find_field] {
                field.setDelegate(Some(ProtocolObject::from_ref(self)));
                if let Some(cell) = field.cell() {
                    cell.setSendsActionOnEndEditing(false);
                }
            }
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

        match kind.as_str() {
            "http" | "https" | "file" => {}
            "about" | "data" | "blob" | "javascript" => return WKNavigationActionPolicy::Allow,
            // Built-in pages show history, so websites may not embed them.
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
        let i = self.ivars();
        let url = self.url();
        let title = self.title();
        let title = if title.is_empty() { "New Tab".to_string() } else { title };
        let title = if i.private { format!("{title} (Private)") } else { title };
        i.window.setTitle(&NSString::from_str(&title));

        // Don't overwrite an address that is being typed.
        if i.address.currentEditor().is_none() {
            let shown = if url == HOME || url == "about:blank" { "" } else { &url };
            i.address.setStringValue(&NSString::from_str(shown));
        }
        let (loading, progress) = unsafe {
            i.back.setEnabled(i.web.canGoBack());
            i.forward.setEnabled(i.web.canGoForward());
            (i.web.isLoading(), i.web.estimatedProgress())
        };
        set_symbol(&i.reload, if loading { "xmark" } else { "arrow.clockwise" }, if loading { "Stop" } else { "Reload" });
        let saved = app::with_store(|s| s.is_bookmarked(&url));
        set_symbol(&i.star, if saved { "star.fill" } else { "star" }, if saved { "Remove bookmark" } else { "Add bookmark" });
        i.star.setEnabled(is_web(&url));

        let secure = url.starts_with("https://") && unsafe { i.web.hasOnlySecureContent() };
        let (symbol, hint) = if secure {
            ("lock.fill", "Connection is encrypted")
        } else if is_web(&url) {
            ("exclamationmark.triangle", "Connection is not fully encrypted")
        } else {
            ("magnifyingglass", "Type an address or a search")
        };
        i.security.setImage(symbol_image(symbol, hint).as_deref());
        i.security.setToolTip(Some(&NSString::from_str(hint)));

        let width = i.window.contentView().map_or(0.0, |v| v.frame().size.width);
        i.progress.setHidden(!loading);
        i.progress.setFrame(rect(0.0, 0.0, width * progress, 2.0));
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
        status.setStringValue(&NSString::from_str(&format!("  {message}")));
        status.setHidden(false);
        unsafe {
            NSObject::cancelPreviousPerformRequestsWithTarget(self);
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

    fn end_download(&self, download: &WKDownload) -> Option<PathBuf> {
        let mut all = self.ivars().downloads.borrow_mut();
        let at = all.iter().position(|(d, _)| ptr::eq(&**d, download))?;
        Some(all.remove(at).1)
    }

    fn select_address(&self) {
        unsafe { self.ivars().address.selectText(None) };
    }

    fn open_find(&self) {
        self.ivars().find_bar.setHidden(false);
        unsafe { self.ivars().find_field.selectText(None) };
    }

    fn close_find(&self) {
        self.ivars().find_bar.setHidden(true);
        self.focus_page();
    }

    fn focus_page(&self) {
        self.ivars().window.makeFirstResponder(Some(&self.ivars().web));
    }

    pub fn url(&self) -> String {
        unsafe { self.ivars().web.URL() }
            .and_then(|u| u.absoluteString())
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    fn title(&self) -> String {
        unsafe { self.ivars().web.title() }.map(|s| s.to_string()).unwrap_or_default()
    }

    pub fn window(&self) -> &NSWindow {
        &self.ivars().window
    }

    pub fn is_private(&self) -> bool {
        self.ivars().private
    }
}

fn new_configuration(private: bool, mtm: MainThreadMarker) -> Retained<WKWebViewConfiguration> {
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

fn build_views(config: &WKWebViewConfiguration, private: bool, mtm: MainThreadMarker) -> Ivars {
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

    let web = unsafe {
        let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, config);
        web.setAllowsBackForwardNavigationGestures(true);
        web.setAllowsMagnification(true);
        web.setInspectable(true);
        web
    };

    let back = button("chevron.left", "Back", mtm);
    let forward = button("chevron.right", "Forward", mtm);
    let reload = button("arrow.clockwise", "Reload", mtm);
    let star = button("star", "Add bookmark", mtm);
    let security = NSImageView::new(mtm);
    fix_width(&security, 16.0);
    let address = field("Search or enter address", mtm);
    let toolbar = row(&[&back, &forward, &reload, &security, &address, &star], mtm);

    let progress = NSBox::new(mtm);
    progress.setBoxType(NSBoxType::Custom);
    progress.setBorderWidth(0.0);
    progress.setFillColor(&NSColor::controlAccentColor());
    let track = NSView::new(mtm);
    track.addSubview(&progress);
    fix_height(&track, 2.0);

    let find_field = field("Find on page", mtm);
    let find_result = NSTextField::labelWithString(ns_string!(""), mtm);
    let previous = button("chevron.up", "Previous match", mtm);
    let next = button("chevron.down", "Next match", mtm);
    let done = button("xmark", "Close", mtm);
    // No target: these travel up the responder chain to the window's delegate.
    unsafe {
        previous.setAction(Some(sel!(findPrevious:)));
        next.setAction(Some(sel!(findNext:)));
        done.setAction(Some(sel!(hideFind:)));
    }
    let find_bar = row(&[&find_field, &find_result, &previous, &next, &done], mtm);
    find_bar.setHidden(true);

    let status = NSTextField::labelWithString(ns_string!(""), mtm);
    status.setTextColor(Some(&NSColor::secondaryLabelColor()));
    status.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
    status.setHidden(true);
    fix_height(&status, 22.0);
    status.setContentCompressionResistancePriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);

    let column = NSStackView::new(mtm);
    column.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    column.setAlignment(NSLayoutAttribute::Leading);
    column.setDistribution(NSStackViewDistribution::Fill);
    column.setSpacing(0.0);
    for view in [&**toolbar as &NSView, &track, &find_bar, &web, &status] {
        view.setTranslatesAutoresizingMaskIntoConstraints(false);
        column.addArrangedSubview(view);
        view.widthAnchor().constraintEqualToAnchor(&column.widthAnchor()).setActive(true);
    }
    web.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Vertical);
    window.setContentView(Some(&column));
    window.setInitialFirstResponder(Some(&web));

    Ivars {
        window,
        web,
        address,
        security,
        back,
        forward,
        reload,
        star,
        progress,
        find_bar,
        find_field,
        find_result,
        status,
        private,
        showing_error: Cell::new(false),
        downloads: RefCell::new(Vec::new()),
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn fix_width(view: &NSView, width: f64) {
    view.widthAnchor().constraintEqualToConstant(width).setActive(true);
}

fn fix_height(view: &NSView, height: f64) {
    view.heightAnchor().constraintEqualToConstant(height).setActive(true);
}

fn symbol_image(name: &str, description: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(description)),
    )
}

fn set_symbol(button: &NSButton, name: &str, hint: &str) {
    button.setImage(symbol_image(name, hint).as_deref());
    button.setToolTip(Some(&NSString::from_str(hint)));
}

fn button(symbol: &str, hint: &str, mtm: MainThreadMarker) -> Retained<NSButton> {
    let b = NSButton::new(mtm);
    b.setTitle(ns_string!(""));
    b.setImagePosition(NSCellImagePosition::ImageOnly);
    b.setBezelStyle(NSBezelStyle::Toolbar);
    b.setShowsBorderOnlyWhileMouseInside(true);
    set_symbol(&b, symbol, hint);
    fix_width(&b, 30.0);
    b
}

fn field(placeholder: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let f = NSTextField::textFieldWithString(ns_string!(""), mtm);
    f.setPlaceholderString(Some(&NSString::from_str(placeholder)));
    f.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);
    f.setFont(Some(&NSFont::systemFontOfSize(13.0)));
    f.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    f.setContentCompressionResistancePriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    if let Some(cell) = f.cell() {
        cell.setUsesSingleLineMode(true);
        cell.setScrollable(true);
    }
    f
}

fn row(views: &[&NSView], mtm: MainThreadMarker) -> Retained<NSStackView> {
    let r = NSStackView::new(mtm);
    r.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    r.setDistribution(NSStackViewDistribution::Fill);
    r.setAlignment(NSLayoutAttribute::CenterY);
    r.setSpacing(6.0);
    r.setEdgeInsets(NSEdgeInsets { top: 0.0, left: 10.0, bottom: 0.0, right: 10.0 });
    for view in views {
        r.addArrangedSubview(view);
    }
    fix_height(&r, 40.0);
    r
}

fn ns_url(text: &str) -> Option<Retained<NSURL>> {
    NSURL::URLWithString(&NSString::from_str(text))
}

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn downloads_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("Downloads")
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A path in `dir` that doesn't exist yet: "a.pdf", then "a 2.pdf", and so on.
fn free_path(dir: PathBuf, suggested: &str) -> PathBuf {
    let name = suggested.replace(['/', ':', '\0'], "-");
    let name = name.trim_start_matches('.');
    let name = if name.is_empty() { "download" } else { name };
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    let mut path = dir.join(name);
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem} {n}{ext}"));
        n += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::free_path;

    #[test]
    fn downloads_never_overwrite_or_escape() {
        let dir = std::env::temp_dir().join(format!("ferrite-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.pdf"), "").unwrap();
        assert_eq!(free_path(dir.clone(), "a.pdf"), dir.join("a 2.pdf"));
        assert_eq!(free_path(dir.clone(), "../../x"), dir.join("-..-x"));
        assert_eq!(free_path(dir.clone(), ""), dir.join("download"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
