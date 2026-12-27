//! Saved passwords: offering to save one after signing in, filling one in when
//! asked, and the ferrite://passwords page. `keychain.rs` stores them.
//!
//! A site is its exact host. It comes from WebKit, never from the page, and is
//! checked again in the page at the moment a password is filled in.

use std::cell::{Cell, RefCell};
use std::ptr;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::*;

use crate::store::{self, Entry, Store};
use crate::ui::{self, rect, Floating, Icon};
use crate::{app, keychain, pages};

pub const URL: &str = "ferrite://passwords";
const SCRIPT: &str = include_str!("passwords.js");
const FILL: &str = "if (location.host === site && window.fillSignIn) return fillSignIn(user, password)";
const NEVER: &str = "never-save.tsv";
/// Long enough for a code sent by text message.
const PATIENCE: Duration = Duration::from_secs(300);

#[link(name = "LocalAuthentication", kind = "framework")]
extern "C" {}

struct Login {
    site: String,
    user: String,
    password: String,
    at: Instant,
}

enum Offer {
    Save(Login),
    Fill(String, Retained<WKFrameInfo>),
}

thread_local! {
    static LISTENER: Retained<Listener> = Listener::new(MainThreadMarker::new().expect("passwords run on the main thread"));
    /// Sites the user never wants to save a password for.
    static NEVER_ASK: RefCell<Vec<Entry>> = RefCell::new(store::read(&Store::default_dir().join(NEVER)));
    /// What the numbers in the passwords page's links stand for.
    static LINKED: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Listener has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FerritePasswords"]
    struct Listener;

    unsafe impl NSObjectProtocol for Listener {}

    unsafe impl WKScriptMessageHandler for Listener {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn received(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            let (web, frame, body) = unsafe { (message.webView(), message.frameInfo(), message.body()) };
            let Some(tab) = web.and_then(|w| app::tabs().into_iter().find(|t| t.shows(&w))) else { return };
            let Ok(body) = body.downcast::<NSArray>() else { return };
            let words: Vec<String> =
                body.iter().filter_map(|w| w.downcast::<NSString>().ok()).map(|w| w.to_string()).collect();
            let Some(site) = site(&frame) else { return };
            let panel = tab.passwords();
            match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
                ["login", user, password] if !tab.is_private() => panel.signing_in(site, user, password),
                ["gone"] => panel.signed_in(&site, unsafe { frame.isMainFrame() }),
                ["focus"] => panel.offer_to_fill(site, frame),
                _ => {}
            }
        }
    }
);

impl Listener {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }
}

fn world(mtm: MainThreadMarker) -> Retained<WKContentWorld> {
    unsafe { WKContentWorld::worldWithName(ns_string!("Ferrite passwords"), mtm) }
}

/// Puts the script that finds sign-in forms in a tab's pages.
pub fn add_script(scripts: &WKUserContentController, mtm: MainThreadMarker) {
    unsafe {
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
            WKUserScript::alloc(mtm),
            &NSString::from_str(SCRIPT),
            WKUserScriptInjectionTime::AtDocumentStart,
            false,
            &world(mtm),
        );
        scripts.addUserScript(&script);
    }
}

/// Starts listening to that script. Once for each tab.
pub fn listen(scripts: &WKUserContentController, mtm: MainThreadMarker) {
    LISTENER.with(|l| unsafe {
        let listener = ProtocolObject::from_ref(&**l);
        scripts.addScriptMessageHandler_contentWorld_name(listener, &world(mtm), ns_string!("passwords"));
    });
}

/// The host, with a port if it's unusual. None if the connection isn't
/// encrypted, because anyone on the network could have changed the page.
fn site(frame: &WKFrameInfo) -> Option<String> {
    let origin = unsafe { frame.securityOrigin() };
    let (kind, host, port) = unsafe { (origin.protocol().to_string(), origin.host().to_string(), origin.port()) };
    site_name(&kind, &host, port)
}

/// The same for an address, for importing. An old http address counts too,
/// because its password will only ever be filled in over https.
pub fn site_of(url: &str) -> Option<String> {
    let url = NSURL::URLWithString(&NSString::from_str(url))?;
    let kind = url.scheme()?.to_string().to_ascii_lowercase();
    let host = url.host()?.to_string().to_ascii_lowercase();
    let port = url.port().map_or(0, |p| p.integerValue());
    match kind.as_str() {
        "https" => site_name("https", &host, if port == 443 { 0 } else { port }),
        "http" => site_name("https", &host, if port == 80 { 0 } else { port }),
        _ => None,
    }
}

fn site_name(kind: &str, host: &str, port: isize) -> Option<String> {
    let this_mac = kind == "http" && (host == "localhost" || host == "127.0.0.1");
    if host.is_empty() || !(kind == "https" || this_mac) {
        return None;
    }
    Some(if port == 0 { host.into() } else { format!("{host}:{port}") })
}

fn never_ask(site: &str) -> bool {
    NEVER_ASK.with(|n| n.borrow().iter().any(|e| e.url == site))
}

fn set_never_ask(site: &str, never: bool) {
    NEVER_ASK.with(|n| {
        let mut list = n.borrow_mut();
        list.retain(|e| e.url != site);
        if never {
            list.push(Entry { time: 1, url: site.into(), title: String::new() });
        }
        if let Err(e) = store::write(&Store::default_dir().join(NEVER), &list) {
            eprintln!("ferrite: cannot save {NEVER}: {e}");
        }
    });
}

/// The strip at the top of a tab that asks to save or fill in a password.
pub struct Panel {
    pub strip: Floating,
    question: Retained<NSTextField>,
    users: Retained<NSPopUpButton>,
    yes: Retained<NSButton>,
    never: Retained<NSButton>,
    close: Icon,
    /// The last sign-in, until it's clear whether it worked.
    pending: RefCell<Option<Login>>,
    offer: RefCell<Option<Offer>>,
    dismissed: Cell<bool>,
}

impl Panel {
    pub fn new(mtm: MainThreadMarker) -> Panel {
        let strip = Floating::new(8.0, mtm);
        strip.view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewMinXMargin
                | NSAutoresizingMaskOptions::ViewMaxXMargin
                | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        let question = ui::label("", mtm);
        question.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        let users = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), rect(0.0, 0.0, 160.0, 26.0), false);
        users.setAccessibilityLabel(Some(ns_string!("Account")));
        // No target: these travel up the responder chain to the window's delegate.
        let button = |title: &NSString, action| unsafe {
            NSButton::buttonWithTitle_target_action(title, None, Some(action), mtm)
        };
        let yes = button(ns_string!("Save"), sel!(acceptPassword:));
        yes.setBezelColor(Some(&NSColor::controlAccentColor()));
        let never = button(ns_string!("Never"), sel!(neverPassword:));
        never.setToolTip(Some(ns_string!("Never ask on this site")));
        let close = Icon::new("xmark", "Not now", 28.0, mtm);
        unsafe { close.button.setAction(Some(sel!(dismissPassword:))) };
        for view in [&**question as &NSView, &users, &yes, &never, &close.view] {
            strip.body.addSubview(view);
        }
        Panel {
            strip,
            question,
            users,
            yes,
            never,
            close,
            pending: RefCell::new(None),
            offer: RefCell::new(None),
            dismissed: Cell::new(false),
        }
    }

    fn signing_in(&self, site: String, user: &str, password: &str) {
        let (user, password) = (user.trim().to_string(), password.to_string());
        self.pending.replace(Some(Login { site, user, password, at: Instant::now() }));
    }

    fn signed_in(&self, site: &str, main_frame: bool) {
        let ours = self.pending.borrow().as_ref().map_or(false, |l| main_frame || l.site == site);
        let Some(mut login) = self.pending.borrow_mut().take_if_true(ours) else { return };
        if login.at.elapsed() > PATIENCE || never_ask(&login.site) {
            return;
        }
        let users = keychain::users(&login.site);
        // Forms for changing a password often leave the name out.
        if login.user.is_empty() && users.len() == 1 {
            login.user = users[0].clone();
        }
        let known = users.contains(&login.user);
        if known && keychain::password(&login.site, &login.user).as_deref() == Some(&*login.password) {
            return;
        }
        let who = if login.user.is_empty() { String::new() } else { format!(" for {}", login.user) };
        let what = if known { "Update" } else { "Save" };
        self.ask(&format!("{what} the password{who} on {}?", login.site), what, &[], !known);
        self.offer.replace(Some(Offer::Save(login)));
    }

    /// If someone was signing in, finds out whether that worked. The wait is for
    /// pages that draw their sign-in form late.
    pub fn page_loaded(&self, web: &WKWebView) {
        if self.pending.borrow().is_some() {
            let look = ns_string!("await new Promise(done => setTimeout(done, 1500)); window.lookForForm?.()");
            unsafe {
                web.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(look, None, None, &world(web.mtm()), None);
            }
        }
    }

    fn offer_to_fill(&self, site: String, frame: Retained<WKFrameInfo>) {
        if self.dismissed.get() || matches!(*self.offer.borrow(), Some(Offer::Save(_))) {
            return;
        }
        let users = keychain::users(&site);
        if !users.is_empty() {
            self.ask(&format!("Sign in to {site}"), "Fill In", &users, false);
            self.offer.replace(Some(Offer::Fill(site, frame)));
        }
    }

    fn ask(&self, question: &str, yes: &str, users: &[String], never: bool) {
        self.question.setStringValue(&NSString::from_str(question));
        self.yes.setTitle(&NSString::from_str(yes));
        self.users.removeAllItems();
        for user in users {
            // Added by hand, because adding by title drops duplicates.
            let name = if user.is_empty() { "No username" } else { user };
            self.users.addItemWithTitle(&NSString::from_str(name));
        }
        self.users.setHidden(users.is_empty());
        self.never.setHidden(!never);

        // SAFETY: the strip is only taken out of its window with the whole tab.
        let page = unsafe { self.strip.view.superview() }.map_or(NSSize::new(800.0, 600.0), |v| v.frame().size);
        self.yes.sizeToFit();
        self.never.sizeToFit();
        self.users.sizeToFit();
        let width = |view: &NSView, most: f64| if view.isHidden() { 0.0 } else { view.frame().size.width.min(most) + 8.0 };
        let rest = width(&self.users, 200.0) + width(&self.never, 200.0) + width(&self.yes, 200.0) + 28.0 + 32.0;
        let text = (self.question.intrinsicContentSize().width.ceil() + 4.0).min((page.width - 40.0 - rest).max(80.0));
        self.question.setFrame(rect(16.0, 13.0, text, 18.0));
        let mut x = 16.0 + text + 8.0;
        for view in [&**self.users as &NSView, &self.never, &self.yes] {
            if !view.isHidden() {
                let size = view.frame().size;
                let w = size.width.min(200.0);
                view.setFrame(rect(x, (44.0 - size.height) / 2.0, w, size.height));
                x += w + 8.0;
            }
        }
        self.close.view.setFrameOrigin(NSPoint::new(x, 8.0));
        let total = x + 36.0;
        self.strip.show(rect((page.width - total) / 2.0, page.height - 60.0, total, 44.0));
    }

    #[cfg(feature = "selftest")]
    pub fn question(&self) -> String {
        self.question.stringValue().to_string()
    }

    /// Save, Update or Fill In. Returns something to tell the user.
    pub fn accept(&self, web: &WKWebView) -> Option<String> {
        let offer = self.offer.take();
        self.strip.hide();
        match offer? {
            Offer::Save(l) => {
                let saved = keychain::save(&l.site, &l.user, &l.password);
                refresh();
                Some(if saved { "Password saved in your Keychain." } else { "The Keychain didn't save the password." }.into())
            }
            Offer::Fill(site, frame) => {
                let at = usize::try_from(self.users.indexOfSelectedItem()).ok()?;
                let user = keychain::users(&site).into_iter().nth(at)?;
                match keychain::password(&site, &user) {
                    Some(password) => fill_in(web, Some(&frame), &site, &user, &password),
                    None => return Some("The Keychain didn't give Ferrite that password.".into()),
                }
                None
            }
        }
    }

    pub fn never(&self) {
        if let Some(Offer::Save(login)) = self.offer.take() {
            set_never_ask(&login.site, true);
            refresh();
        }
        self.strip.hide();
    }

    pub fn dismiss(&self) {
        self.dismissed.set(true);
        self.offer.take();
        self.strip.hide();
    }

    /// The form that asked is gone. An offer to save stays until it's answered.
    pub fn page_changed(&self) {
        self.dismissed.set(false);
        if matches!(*self.offer.borrow(), Some(Offer::Fill(..))) {
            self.strip.hide();
        }
        if !self.strip.is_open() {
            self.offer.take();
        }
    }
}

trait TakeIf<T> {
    fn take_if_true(&mut self, yes: bool) -> Option<T>;
}

impl<T> TakeIf<T> for Option<T> {
    fn take_if_true(&mut self, yes: bool) -> Option<T> {
        if yes { self.take() } else { None }
    }
}

/// The frame may have moved to another site since it asked, so the script
/// checks where it is before it uses the password.
fn fill_in(web: &WKWebView, frame: Option<&WKFrameInfo>, site: &str, user: &str, password: &str) {
    let words = [site, user, password].map(NSString::from_str);
    let words: Vec<&AnyObject> = words.iter().map(|w| &***w as &AnyObject).collect();
    let names = [ns_string!("site"), ns_string!("user"), ns_string!("password")];
    let arguments = NSDictionary::from_slices(&names, &words);
    unsafe {
        web.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
            &NSString::from_str(FILL),
            Some(&arguments),
            frame,
            &world(web.mtm()),
            None,
        );
    }
}

#[cfg(feature = "selftest")]
pub fn fill_in_page(web: &WKWebView, site: &str, user: &str, password: &str) -> bool {
    fill_in(web, None, site, user, password);
    true
}

/// The ferrite://passwords page. It never contains a password.
pub fn page() -> String {
    let saved = keychain::accounts();
    let row = |title: &str, detail: &str, links: String| {
        format!("<li><div><b>{}</b><span>{}</span></div>{links}</li>", pages::escape(title), pages::escape(detail))
    };
    let mut body = String::from("<h1>Passwords</h1><p>They're kept in your Mac's Keychain. Copying one asks for Touch ID or your Mac's password.</p>");
    if saved.is_empty() {
        body.push_str("<p>Sign in to a site and Ferrite will offer to save the password.</p>");
    } else {
        let rows: String = saved
            .iter()
            .map(|(site, user)| {
                let id = number(site, user);
                let links = pages::command_link(URL, "copy", id, "Copy password") + &pages::command_link(URL, "delete", id, "Delete");
                row(site, if user.is_empty() { "No username" } else { user }, links)
            })
            .collect();
        body.push_str(&format!("<ul>{rows}</ul>"));
    }
    let never: String = NEVER_ASK.with(|n| {
        let list = n.borrow();
        let rows = list.iter().map(|e| row(&e.url, "", pages::command_link(URL, "ask", number(&e.url, ""), "Ask again")));
        rows.collect()
    });
    if !never.is_empty() {
        body.push_str(&format!("<h2 class=later>Never saved</h2><ul>{never}</ul>"));
    }
    pages::page("Passwords", "plain", &format!("<main class=rows>{body}</main>"), "")
}

fn number(site: &str, user: &str) -> usize {
    LINKED.with(|l| {
        let mut all = l.borrow_mut();
        all.iter().position(|(s, u)| s == site && u == user).unwrap_or_else(|| {
            all.push((site.into(), user.into()));
            all.len() - 1
        })
    })
}

/// Does what a link on the passwords page asks for. False if it isn't one.
pub fn act(url: &str, mtm: MainThreadMarker) -> bool {
    let Some((verb, id)) = pages::command(url, URL) else { return false };
    let Some((site, user)) = LINKED.with(|l| l.borrow().get(id).cloned()) else { return true };
    match verb {
        "copy" => confirm_user(id, mtm),
        "ask" => {
            set_never_ask(&site, false);
            refresh();
        }
        "delete" => {
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str(&format!("Delete the password for {site}?")));
            alert.setInformativeText(ns_string!("It will be removed from your Keychain. You can't undo this."));
            alert.addButtonWithTitle(ns_string!("Delete"));
            alert.addButtonWithTitle(ns_string!("Cancel"));
            if alert.runModal() == NSAlertFirstButtonReturn {
                if !keychain::delete(&site, &user) {
                    app::say("The Keychain didn't delete that password.");
                }
                refresh();
            }
        }
        _ => {}
    }
    true
}

/// Asks for Touch ID or the Mac's password, then copies.
fn confirm_user(id: usize, _: MainThreadMarker) {
    const OWNER_OF_THIS_MAC: isize = 2;
    // Called on a thread of its own, so it only passes the answer on.
    let answered = RcBlock::new(move |ok: Bool, _: *mut NSError| {
        let copy = RcBlock::new(move || {
            if ok.as_bool() {
                copy(id);
            }
        });
        unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&copy) };
    });
    // SAFETY: these match LAContext's documented methods.
    unsafe {
        let context: Retained<NSObject> = msg_send![objc2::class!(LAContext), new];
        let _: () = msg_send![
            &*context,
            evaluatePolicy: OWNER_OF_THIS_MAC,
            localizedReason: ns_string!("copy a saved password"),
            reply: &*answered
        ];
    }
}

fn copy(id: usize) {
    let Some((site, user)) = LINKED.with(|l| l.borrow().get(id).cloned()) else { return };
    let Some(password) = keychain::password(&site, &user) else {
        return app::say("The Keychain didn't give Ferrite that password.");
    };
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    // Asks clipboard managers not to keep it.
    board.setString_forType(ns_string!(""), ns_string!("org.nspasteboard.ConcealedType"));
    board.setString_forType(&NSString::from_str(&password), unsafe { NSPasteboardTypeString });
    let ours = board.changeCount();
    let forget = RcBlock::new(move |_: ptr::NonNull<NSTimer>| {
        if board.changeCount() == ours {
            board.clearContents();
        }
    });
    // SAFETY: the block is only called on this thread.
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(60.0, false, &forget) };
    app::say("Password copied. It leaves the clipboard in a minute.");
}

fn refresh() {
    app::refresh(URL);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_encrypted_sites_count() {
        assert_eq!(site_name("https", "a.com", 0).as_deref(), Some("a.com"));
        assert_eq!(site_name("https", "a.com", 8443).as_deref(), Some("a.com:8443"));
        assert_eq!(site_name("http", "localhost", 3000).as_deref(), Some("localhost:3000"));
        assert_eq!(site_name("http", "a.com", 0), None);
        assert_eq!(site_name("https", "", 0), None);
        assert_eq!(site_name("ferrite", "home", 0), None);
    }
}
