//! Serves the built-in ferrite:// pages to WebKit.

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_foundation::*;
use objc2_web_kit::*;

use crate::{app, downloads, pages, passwords, settings};

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Pages has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FerritePages"]
    pub struct Pages;

    unsafe impl NSObjectProtocol for Pages {}

    unsafe impl WKURLSchemeHandler for Pages {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start(&self, web: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            // SAFETY: called on the main thread, and answered before returning,
            // so the task can't have been stopped in between.
            unsafe {
                let request = task.request();
                let private = !web.configuration().websiteDataStore().isPersistent();
                // Only as a page of its own, never as part of a website.
                let own_page = request
                    .mainDocumentURL()
                    .and_then(|u| u.scheme())
                    .map_or(false, |s| s.to_string() == "ferrite");
                let html = request
                    .URL()
                    .filter(|_| own_page)
                    .and_then(|u| u.host())
                    .and_then(|h| match h.to_string().as_str() {
                        "downloads" => Some(downloads::page(private)),
                        "settings" => Some(settings::page()),
                        "passwords" => Some(passwords::page()),
                        name => app::with_store(|s| pages::internal(name, s, private)),
                    });
                let (Some(url), Some(html)) = (request.URL(), html) else {
                    let error = NSError::errorWithDomain_code_userInfo(NSURLErrorDomain, -1100, None);
                    return task.didFailWithError(&error);
                };
                let data = NSData::with_bytes(html.as_bytes());
                let response = NSURLResponse::initWithURL_MIMEType_expectedContentLength_textEncodingName(
                    NSURLResponse::alloc(),
                    &url,
                    Some(ns_string!("text/html")),
                    data.length() as isize,
                    Some(ns_string!("utf-8")),
                );
                task.didReceiveResponse(&response);
                task.didReceiveData(&data);
                task.didFinish();
            }
        }

        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop(&self, _web: &WKWebView, _task: &ProtocolObject<dyn WKURLSchemeTask>) {}
    }
);

impl Pages {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }
}
