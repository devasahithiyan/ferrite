//! Notices when a newer Ferrite is on GitHub. It asks once a day for the
//! version number there and sends nothing about you. It never installs anything.

use std::cell::RefCell;
use std::ptr;
use std::time::{SystemTime, UNIX_EPOCH};

use block2::RcBlock;
use objc2_foundation::*;

use crate::{app, settings};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const PROJECT: &str = "https://github.com/devasahithiyan/ferrite";
pub const SOURCE: &str = "https://raw.githubusercontent.com/devasahithiyan/ferrite/main/Cargo.toml";
const DAY: u64 = 86_400;

thread_local! {
    static NEWER: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The newer version, if one has been found.
pub fn newer() -> Option<String> {
    NEWER.with(|n| n.borrow().clone())
}

/// Checks now, and then as each day passes while Ferrite stays open.
pub fn start() {
    if cfg!(feature = "selftest") {
        return;
    }
    check_if_due();
    let hourly = RcBlock::new(|_: ptr::NonNull<NSTimer>| check_if_due());
    // SAFETY: the block is only called on this thread.
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(3600.0, true, &hourly) };
}

fn check_if_due() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let last = settings::get("update-checked").and_then(|t| t.parse().ok()).unwrap_or(0);
    // A clock that was once set ahead shouldn't stop the checks for good.
    if settings::is_on("updates") && (now >= last + DAY || last > now) {
        settings::set("update-checked", Some(&now.to_string()));
        check(SOURCE, false);
    }
}

/// `asked` is whether the user is waiting for an answer.
pub fn check(source: &str, asked: bool) {
    let Some(url) = NSURL::URLWithString(&NSString::from_str(source)) else { return };
    let done = RcBlock::new(move |data: *mut NSData, _: *mut NSURLResponse, _: *mut NSError| {
        // SAFETY: valid or null, and called on the main queue as set below.
        let text = unsafe { data.as_ref() }.map(|d| String::from_utf8_lossy(&d.to_vec()).into_owned());
        let found = text.as_deref().and_then(version);
        let newer = found.filter(|v| number(v) > number(CURRENT)).map(str::to_string);
        let message = match (&newer, found) {
            (Some(v), _) => format!("Ferrite {v} is available. See Settings."),
            (None, Some(_)) => "Ferrite is up to date.".into(),
            (None, None) => "Ferrite couldn't check for updates.".into(),
        };
        if asked || newer.is_some() {
            app::say(&message);
        }
        if found.is_some() {
            NEWER.with(|n| n.replace(newer));
            app::refresh(settings::URL);
        }
    });
    // SAFETY: the completion block runs on the main queue.
    unsafe {
        let session = NSURLSession::sessionWithConfiguration_delegate_delegateQueue(
            &NSURLSessionConfiguration::ephemeralSessionConfiguration(),
            None,
            Some(&NSOperationQueue::mainQueue()),
        );
        session.dataTaskWithURL_completionHandler(&url, &done).resume();
        session.finishTasksAndInvalidate();
    }
}

/// The package's version in a Cargo.toml.
fn version(manifest: &str) -> Option<&str> {
    let line = manifest.lines().find(|l| l.starts_with("version"))?;
    let v = line.split('"').nth(1)?;
    number(v).map(|_| v)
}

fn number(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.split('.').map(|p| p.parse().ok());
    let all = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(number("0.10.0") > number("0.9.9"));
        assert_eq!(number("1.2"), None);
        assert_eq!(number("1.2.x"), None);
        assert_eq!(version("[package]\nname = \"x\"\nversion = \"1.2.3\"\nrust-version = \"1.73\""), Some("1.2.3"));
        assert_eq!(version("404: Not Found"), None);
    }

    #[test]
    fn the_app_bundle_has_the_same_version() {
        let plist = include_str!("../macos/Info.plist");
        assert!(plist.contains(&format!("<key>CFBundleShortVersionString</key><string>{CURRENT}</string>")));
    }
}
