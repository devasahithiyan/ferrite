//! Turns public filter lists into rules for WebKit, using Brave's ad-block
//! engine. Preparing them takes seconds and a lot of memory, so a second copy of
//! Ferrite does it and then exits. The window never waits for it.

use std::cell::{Cell, RefCell};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::process::Command;
use std::ptr;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use adblock::lists::{FilterSet, ParseOptions, RuleTypes};
use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_foundation::*;
use objc2_web_kit::*;

use crate::store::{self, Entry, Store};
use crate::{app, blocker, settings};

/// The argument that makes a copy of Ferrite prepare the lists.
pub const FLAG: &str = "--update-lists";
const SITE: &str = "https://easylist.to/easylist/";
const SAVED: &str = "lists.tsv";
const DAY: u64 = 86_400;

/// WebKit's name for each set of rules, the list it comes from, and which part.
const PARTS: [(&str, &str, RuleTypes); 3] = [
    ("ads", "easylist.txt", RuleTypes::NetworkOnly),
    ("hide", "easylist.txt", RuleTypes::CosmeticOnly),
    ("track", "easyprivacy.txt", RuleTypes::NetworkOnly),
];

thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// Every set of rules WebKit should have once the lists are ready.
pub fn names() -> impl Iterator<Item = &'static str> {
    PARTS.iter().map(|p| p.0).chain([blocker::EXTRA])
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What was prepared last: when, the number of rules, and a mark that changes
/// with the lists or with Ferrite's version.
fn last() -> Option<(u64, usize, String)> {
    let saved = store::read(&Store::default_dir().join(SAVED)).into_iter().next()?;
    Some((saved.time, saved.url.parse().ok()?, saved.title))
}

/// For the settings page.
pub fn summary() -> String {
    let Some((time, count, _)) = last() else {
        return "A short built-in list, until EasyList has been downloaded".into();
    };
    let when = match now().saturating_sub(time) / DAY {
        0 => "in the last day".into(),
        1 => "a day ago".into(),
        n => format!("{n} days ago"),
    };
    format!("EasyList and EasyPrivacy, {count} rules, checked {when}")
}

/// Updates the lists now if they're due, and then as each day passes.
pub fn start(mtm: MainThreadMarker) {
    if cfg!(feature = "selftest") {
        return;
    }
    update_if_due(mtm);
    let hourly = RcBlock::new(move |_: ptr::NonNull<NSTimer>| update_if_due(mtm));
    // SAFETY: the block is only called on this thread.
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(3600.0, true, &hourly) };
}

fn update_if_due(mtm: MainThreadMarker) {
    let tried = settings::get("lists-tried").and_then(|t| t.parse().ok()).unwrap_or(0);
    // A list that can't be had, say offline, is tried again after an hour.
    let wait = if last().is_some_and(|l| l.0 >= tried) { DAY } else { 3500 };
    let new_version = last().is_some_and(|l| !l.2.starts_with(&mark("")));
    if blocker::is_on() && (new_version || now() >= tried + wait || tried > now()) {
        update(false, mtm);
    }
}

/// `asked` is whether the user is waiting for an answer.
pub fn update(asked: bool, _: MainThreadMarker) {
    if RUNNING.with(|r| r.replace(true)) {
        return;
    }
    settings::set("lists-tried", Some(&now().to_string()));
    if asked {
        app::say("Updating the ad lists…");
    }
    std::thread::spawn(move || {
        let run = |me| Command::new("/usr/bin/nice").arg(me).arg(FLAG).status();
        let ok = std::env::current_exe().and_then(run).is_ok_and(|s| s.success());
        let finish = RcBlock::new(move || {
            let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
            RUNNING.with(|r| r.set(false));
            let done = move || {
                if asked {
                    app::say(if ok { "The ad lists are up to date." } else { "Ferrite couldn't update the ad lists." });
                }
                app::refresh(settings::URL);
            };
            if ok { blocker::prepare(mtm, done) } else { done() }
        });
        // SAFETY: everything the block uses is made on the main thread.
        unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&finish) };
    });
}

/// What the second copy does. Returns its exit code. If anything goes wrong, the
/// rules from last time stay.
pub fn run() -> i32 {
    let mtm = MainThreadMarker::new().expect("runs on the main thread");
    match prepare(mtm) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ferrite: ad lists not updated: {e}");
            1
        }
    }
}

fn prepare(mtm: MainThreadMarker) -> Result<(), String> {
    let site = std::env::var("FERRITE_LISTS").ok().filter(|_| cfg!(feature = "selftest"));
    let site = site.as_deref().unwrap_or(SITE);
    let ads = fetch(&format!("{site}easylist.txt"))?;
    let trackers = fetch(&format!("{site}easyprivacy.txt"))?;
    let mut hash = DefaultHasher::new();
    (&ads, &trackers).hash(&mut hash);
    let new = mark(&format!("{:x}", hash.finish()));
    let mut count = 0;
    match last() {
        Some((_, n, old)) if old == new => count = n,
        _ => {
            for (name, file, part) in PARTS {
                let (rules, n) = convert(if file == "easylist.txt" { &ads } else { &trackers }, part)?;
                compile(name, &rules, mtm)?;
                count += n;
            }
            compile(blocker::EXTRA, &blocker::extra(), mtm)?;
        }
    }
    let saved = Entry { time: now(), url: count.to_string(), title: new };
    store::write(&Store::default_dir().join(SAVED), &[saved]).map_err(|e| e.to_string())
}

fn mark(hash: &str) -> String {
    format!("{} {hash}", env!("CARGO_PKG_VERSION"))
}

/// The rules in WebKit's format, and how many there are.
fn convert(list: &str, part: RuleTypes) -> Result<(String, usize), String> {
    let mut set = FilterSet::new(true);
    set.add_filter_list(list.to_string(), ParseOptions { rule_types: part, ..Default::default() });
    let (rules, _) = set.into_content_blocking().map_err(|_| "can't convert the list")?;
    let json = serde_json::to_string(&rules).map_err(|e| e.to_string())?;
    Ok((json, rules.len()))
}

/// Runs the main thread's loop until there is an answer.
fn wait<T>(answer: &RefCell<Option<Result<T, String>>>) -> Result<T, String> {
    loop {
        if let Some(answer) = answer.take() {
            return answer;
        }
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));
    }
}

fn fetch(url: &str) -> Result<String, String> {
    let address = NSURL::URLWithString(&NSString::from_str(url)).ok_or("bad address")?;
    let answer = Rc::new(RefCell::new(None));
    let told = answer.clone();
    let done = RcBlock::new(move |data: *mut NSData, response: *mut NSURLResponse, error: *mut NSError| {
        // SAFETY: each is valid or null, and this is called on the main queue.
        let (data, response, error) = unsafe { (data.as_ref(), response.as_ref(), error.as_ref()) };
        let status = response.and_then(|r| r.downcast_ref::<NSHTTPURLResponse>()).map_or(0, |r| r.statusCode());
        let text = data.map(|d| String::from_utf8_lossy(&d.to_vec()).into_owned()).unwrap_or_default();
        told.replace(Some(match error {
            Some(e) => Err(e.localizedDescription().to_string()),
            None if status == 200 && is_list(&text) => Ok(text),
            None => Err(format!("unexpected answer, status {status}")),
        }));
    });
    // SAFETY: the completion block runs on the main queue.
    unsafe {
        let session = NSURLSession::sessionWithConfiguration_delegate_delegateQueue(
            &NSURLSessionConfiguration::ephemeralSessionConfiguration(),
            None,
            Some(&NSOperationQueue::mainQueue()),
        );
        session.dataTaskWithURL_completionHandler(&address, &done).resume();
        session.finishTasksAndInvalidate();
    }
    wait(&answer)
}

/// Not an error page or a Wi-Fi sign-in page.
fn is_list(text: &str) -> bool {
    text.starts_with("[Adblock") && (text.len() > 100_000 || cfg!(any(test, feature = "selftest")))
}

fn compile(name: &str, rules: &str, mtm: MainThreadMarker) -> Result<(), String> {
    let store = blocker::rule_store(mtm).ok_or("no place for the rules")?;
    let answer = Rc::new(RefCell::new(None));
    let told = answer.clone();
    let done = RcBlock::new(move |_: *mut WKContentRuleList, error: *mut NSError| {
        // SAFETY: valid or null.
        let error = unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string());
        told.replace(Some(error.map_or(Ok(()), Err)));
    });
    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
            Some(&NSString::from_str(name)),
            Some(&NSString::from_str(rules)),
            Some(&done),
        );
    }
    wait(&answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "[Adblock Plus 2.0]\n! Title: x\n||ads.example^$third-party\n@@||ads.example/ok.js\n##.banner\nnews.example##.promo\n";

    #[test]
    fn lists_become_webkit_rules() {
        let (block, _) = convert(LIST, RuleTypes::NetworkOnly).unwrap();
        assert!(block.contains("ads") && block.contains(r#""type":"block""#) && block.contains("ignore-previous-rules"));
        assert!(!block.contains(".banner"));
        let (hide, n) = convert(LIST, RuleTypes::CosmeticOnly).unwrap();
        assert!(n == 2 && hide.contains(".banner") && hide.contains("news.example") && !hide.contains("block"));
    }

    #[test]
    fn other_pages_are_not_lists() {
        assert!(is_list(LIST));
        assert!(!is_list("<!doctype html><title>Sign in to Wi-Fi</title>"));
    }
}
