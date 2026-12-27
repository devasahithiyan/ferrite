//! The ad blocker. WebKit does the blocking inside its own processes, from a
//! list of rules, so Ferrite never sees what a page requests. The rules come from
//! public lists (see `lists.rs`), or from a short one here until those are ready.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, Message};
use objc2_foundation::*;
use objc2_web_kit::*;

use crate::store::{self, Entry, Store};
use crate::{lists, passwords};

/// Companies whose servers exist to show ads or follow people between sites,
/// one per line. Written for Ferrite, not copied from a published list.
const SERVERS: &str = include_str!("blocklist.txt");

/// Ad requests on servers that also do useful things.
const PATHS: [&str; 4] = [
    r"^[^:]+://+([^:/]+\\.)?facebook\\.com/tr[/?]",
    r"^[^:]+://+([^:/]+\\.)?google\\.[a-z.]+/pagead/",
    r"^[^:]+://+([^:/]+\\.)?google\\.[a-z.]+/ads/",
    r"^[^:]+://+bat\\.bing\\.com/",
];

/// The empty boxes ads leave behind, and ads that come from the site itself.
const HIDDEN: [(&str, &str); 3] = [
    ("", ".adsbygoogle, [id^='google_ads_iframe'], [id^='div-gpt-ad'], [id^='taboola-'], .OUTBRAIN"),
    (r#""*youtube.com""#, "ytd-ad-slot-renderer, ytd-in-feed-ad-layout-renderer, #masthead-ad, #player-ads"),
    (r#""*google.com","*google.co.in","*google.co.uk""#, "#tads, #tadsb, #bottomads"),
];

/// The name of the rules from `extra`.
pub const EXTRA: &str = "extra";
const ALLOWED: &str = "ads-allowed.tsv";

thread_local! {
    static RULES: RefCell<Vec<Retained<WKContentRuleList>>> = const { RefCell::new(Vec::new()) };
    /// Goes up when `RULES` changes, so that tabs know to take the new ones.
    static EDITION: Cell<u32> = const { Cell::new(1) };
    /// Sites the user allows ads on. A time of 0 marks one from a private
    /// window, which is never saved.
    static SITES: RefCell<Vec<Entry>> = RefCell::new(store::read(&Store::default_dir().join(ALLOWED)));
}

fn off_key() -> &'static NSString {
    ns_string!("AllowAds")
}

/// On unless the user turned it off.
pub fn is_on() -> bool {
    !NSUserDefaults::standardUserDefaults().boolForKey(off_key())
}

/// Works at once, for pages loaded from now on.
pub fn toggle() {
    NSUserDefaults::standardUserDefaults().setBool_forKey(is_on(), off_key());
}

/// The site an address belongs to, in the form the rules use.
pub fn site(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    // One bad name would stop WebKit from accepting any of the rules.
    let plain = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    plain.then_some(host)
}

pub fn is_allowed(site: &str) -> bool {
    SITES.with(|s| s.borrow().iter().any(|e| e.url == site))
}

pub fn toggle_site(site: &str, private: bool) {
    let saved: Vec<Entry> = SITES.with(|s| {
        let mut sites = s.borrow_mut();
        let before = sites.len();
        sites.retain(|e| e.url != site);
        if sites.len() == before {
            sites.push(Entry { time: u64::from(!private), url: site.into(), title: String::new() });
        }
        sites.iter().filter(|e| e.time > 0).cloned().collect()
    });
    if let Err(e) = store::write(&Store::default_dir().join(ALLOWED), &saved) {
        eprintln!("ferrite: cannot save {ALLOWED}: {e}");
    }
}

/// Where WebKit keeps the rules it has prepared.
pub fn rule_store(mtm: MainThreadMarker) -> Option<Retained<WKContentRuleListStore>> {
    let folder = Store::default_dir().join("rules");
    if let Err(e) = std::fs::create_dir_all(&folder) {
        eprintln!("ferrite: cannot make {}: {e}", folder.display());
    }
    let folder = NSURL::fileURLWithPath(&NSString::from_str(&folder.to_string_lossy()));
    unsafe { WKContentRuleListStore::storeWithURL(Some(&folder), mtm) }
}

/// Finds the rules made from the public lists, or else makes the short built-in
/// ones. Then calls `then`, even if something went wrong.
pub fn prepare(mtm: MainThreadMarker, then: impl Fn() + 'static) {
    let Some(store) = rule_store(mtm) else { return then() };
    find(store, lists::names().collect(), Vec::new(), Rc::new(then));
}

fn find(store: Retained<WKContentRuleListStore>, mut names: Vec<&'static str>, found: Vec<Retained<WKContentRuleList>>, then: Rc<dyn Fn()>) {
    let Some(name) = names.pop() else { return use_rules(found, &*then) };
    let place = store.clone();
    // SAFETY: WebKit calls the blocks on the main thread with a valid object or null.
    let done = RcBlock::new(move |rules: *mut WKContentRuleList, _: *mut NSError| match unsafe { rules.as_ref() } {
        Some(rules) => {
            let mut found = found.clone();
            found.push(rules.retain());
            find(place.clone(), names.clone(), found, then.clone());
        }
        None => use_short_list(&place, then.clone()),
    });
    unsafe { store.lookUpContentRuleListForIdentifier_completionHandler(Some(&NSString::from_str(name)), Some(&done)) };
}

fn use_short_list(store: &WKContentRuleListStore, then: Rc<dyn Fn()>) {
    let done = RcBlock::new(move |rules: *mut WKContentRuleList, error: *mut NSError| {
        // SAFETY: WebKit passes one valid object or the other.
        let (rules, error) = unsafe { (rules.as_ref(), error.as_ref()) };
        if let Some(error) = error {
            eprintln!("ferrite: ad blocking is off: {}", error.localizedDescription());
        }
        use_rules(rules.map(|r| r.retain()).into_iter().collect(), &*then);
    });
    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
            Some(ns_string!("short")),
            Some(&NSString::from_str(&short())),
            Some(&done),
        );
    }
}

fn use_rules(rules: Vec<Retained<WKContentRuleList>>, then: &dyn Fn()) {
    RULES.with(|r| r.replace(rules));
    EDITION.with(|e| e.set(e.get() + 1));
    then();
}

/// Gives a tab the right rules for the page it's about to load. `has` remembers
/// what the tab was given last.
pub fn follow(scripts: &WKUserContentController, url: &str, has: &Cell<u32>, mtm: MainThreadMarker) {
    let block = is_on() && !site(url).map_or(false, |s| is_allowed(&s));
    let wants = EDITION.with(|e| e.get()) * 2 + u32::from(block);
    if has.replace(wants) == wants {
        return;
    }
    unsafe {
        scripts.removeAllContentRuleLists();
        scripts.removeAllUserScripts();
        passwords::add_script(scripts, mtm);
        if block {
            RULES.with(|r| r.borrow().iter().for_each(|rules| scripts.addContentRuleList(rules)));
            let youtube = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                ns_string!(include_str!("youtube.js")),
                WKUserScriptInjectionTime::AtDocumentStart,
                false,
            );
            scripts.addUserScript(&youtube);
        }
    }
}

/// The short list, in WebKit's rule format. Pages you visit are never blocked,
/// only what they load from somebody else.
fn short() -> String {
    let block = |filter: &str| {
        format!(r#"{{"trigger":{{"url-filter":"{filter}","load-type":["third-party"]}},"action":{{"type":"block"}}}}"#)
    };
    let mut all: Vec<String> = servers()
        .map(|s| block(&format!(r"^[^:]+://+([^:/]+\\.)?{}[:/]", s.replace('.', r"\\."))))
        .chain(PATHS.iter().map(|p| block(p)))
        .collect();
    all.extend(hidden());
    format!("[{}]", all.join(","))
}

/// Used along with the public lists.
pub fn extra() -> String {
    format!("[{}]", hidden().collect::<Vec<_>>().join(","))
}

fn hidden() -> impl Iterator<Item = String> {
    HIDDEN.iter().map(|(domains, selector)| {
        let only = if domains.is_empty() { String::new() } else { format!(r#","if-domain":[{domains}]"#) };
        format!(r#"{{"trigger":{{"url-filter":".*"{only}}},"action":{{"type":"css-display-none","selector":"{selector}"}}}}"#)
    })
}

fn servers() -> impl Iterator<Item = &'static str> {
    let listed = SERVERS.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    // The self-test's own ad server.
    listed.chain(cfg!(feature = "selftest").then_some("localhost"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_come_out_plain() {
        assert_eq!(site("https://www.Example.com:8080/a?b").as_deref(), Some("example.com"));
        assert_eq!(site("http://me@news.example.com").as_deref(), Some("news.example.com"));
        assert_eq!(site("https://a\"b.com/"), None);
        assert_eq!(site("ferrite://home"), None);
    }

    #[test]
    fn the_list_has_only_plain_names() {
        let mut names: Vec<_> = servers().collect();
        assert!(names.iter().all(|n| site(&format!("https://{n}/")).as_deref() == Some(*n)));
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "listed twice");
    }
}
