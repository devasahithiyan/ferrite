//! The ad blocker. WebKit does the blocking inside its own processes, from a
//! list of rules built here, so Ferrite never sees what a page requests.

use std::cell::RefCell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, Message};
use objc2_foundation::*;
use objc2_web_kit::*;

use crate::store::{self, Entry, Store};
use crate::app;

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

const ALLOWED: &str = "ads-allowed.tsv";

thread_local! {
    static RULES: RefCell<Option<Retained<WKContentRuleList>>> = const { RefCell::new(None) };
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

pub fn toggle(mtm: MainThreadMarker, then: impl Fn() + 'static) {
    NSUserDefaults::standardUserDefaults().setBool_forKey(is_on(), off_key());
    update(mtm, then);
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

pub fn toggle_site(site: &str, private: bool, mtm: MainThreadMarker, then: impl Fn() + 'static) {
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
    update(mtm, then);
}

/// Prepares the rules and gives them to every open tab, then calls `then`,
/// even if something went wrong.
pub fn update(mtm: MainThreadMarker, then: impl Fn() + 'static) {
    let use_rules = move |rules: Option<Retained<WKContentRuleList>>| {
        RULES.with(|r| r.replace(rules));
        for tab in app::tabs() {
            attach(&tab.scripts());
        }
        then();
    };
    // SAFETY: WebKit calls the block on the main thread.
    let store = unsafe { WKContentRuleListStore::defaultStore(mtm) };
    let Some(store) = store.filter(|_| is_on()) else { return use_rules(None) };
    let rules = SITES.with(|s| rules(s.borrow().iter().map(|e| e.url.as_str())));
    let done = RcBlock::new(move |rules: *mut WKContentRuleList, error: *mut NSError| {
        // SAFETY: WebKit passes one valid object or the other.
        let (rules, error) = unsafe { (rules.as_ref(), error.as_ref()) };
        if let Some(error) = error {
            eprintln!("ferrite: ad blocking is off: {}", error.localizedDescription());
        }
        use_rules(rules.map(|r| r.retain()));
    });
    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
            Some(ns_string!("ads")),
            Some(&NSString::from_str(&rules)),
            Some(&done),
        );
    }
}

/// Makes a tab follow the current rules.
pub fn attach(scripts: &WKUserContentController) {
    unsafe {
        scripts.removeAllContentRuleLists();
        if let Some(rules) = RULES.with(|r| r.borrow().clone()) {
            scripts.addContentRuleList(&rules);
        }
    }
}

/// WebKit's rule format. Pages you visit are never blocked, only what they load
/// from somebody else.
fn rules<'a>(allowed: impl Iterator<Item = &'a str>) -> String {
    let block = |filter: &str| {
        format!(r#"{{"trigger":{{"url-filter":"{filter}","load-type":["third-party"]}},"action":{{"type":"block"}}}}"#)
    };
    let mut all: Vec<String> = servers()
        .map(|s| block(&format!(r"^[^:]+://+([^:/]+\\.)?{}[:/]", s.replace('.', r"\\."))))
        .chain(PATHS.iter().map(|p| block(p)))
        .collect();
    for (domains, selector) in HIDDEN {
        let only = if domains.is_empty() { String::new() } else { format!(r#","if-domain":[{domains}]"#) };
        all.push(format!(
            r#"{{"trigger":{{"url-filter":".*"{only}}},"action":{{"type":"css-display-none","selector":"{selector}"}}}}"#
        ));
    }
    let allowed: Vec<String> = allowed.map(|s| format!(r#""*{s}""#)).collect();
    if !allowed.is_empty() {
        all.push(format!(
            r#"{{"trigger":{{"url-filter":".*","if-domain":[{}]}},"action":{{"type":"ignore-previous-rules"}}}}"#,
            allowed.join(",")
        ));
    }
    format!("[{}]", all.join(","))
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

    #[test]
    fn allowed_sites_come_last() {
        assert!(!rules([].into_iter()).contains("ignore-previous-rules"));
        assert!(rules(["a.com"].into_iter()).ends_with(r#""if-domain":["*a.com"]},"action":{"type":"ignore-previous-rules"}}]"#));
    }
}
