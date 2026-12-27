//! Downloads: saving files, and the ferrite://downloads page that lists them.
//! They belong to the app, so closing the tab one came from doesn't stop it.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{SystemTime, UNIX_EPOCH};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::*;
use objc2_web_kit::*;

use crate::store::{self, Entry, Store};
use crate::{app, pages};

pub const URL: &str = "ferrite://downloads";
const SAVED: &str = "downloads.tsv";
const MAX_SAVED: usize = 200;

enum State {
    Running(Retained<WKDownload>),
    Done,
    Failed(String),
    Cancelled,
}

struct Item {
    id: usize,
    state: State,
    /// Empty until WebKit has asked where to save it.
    path: PathBuf,
    site: String,
    time: u64,
    private: bool,
}

thread_local! {
    /// Oldest first.
    static ITEMS: RefCell<Vec<Item>> = RefCell::new(saved());
    static NEXT: Cell<usize> = const { Cell::new(MAX_SAVED) };
    static TICKING: Cell<bool> = const { Cell::new(false) };
    /// In every link that does something, so a website can't make its own.
    static KEY: u64 = RandomState::new().build_hasher().finish();
    static SAVER: Retained<Saver> = Saver::new(MainThreadMarker::new().expect("downloads run on the main thread"));
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Saver has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FerriteDownloads"]
    struct Saver;

    unsafe impl NSObjectProtocol for Saver {}

    unsafe impl WKDownloadDelegate for Saver {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn destination(
            &self,
            download: &WKDownload,
            response: &NSURLResponse,
            name: &NSString,
            done: &DynBlock<dyn Fn(*mut NSURL)>,
        ) {
            let path = free_path(downloads_dir(), &name.to_string());
            let site = response.URL().and_then(|u| u.host()).map(|h| h.to_string()).unwrap_or_default();
            change(download, |item| {
                item.path = path.clone();
                item.site = store::bare(&site).to_string();
            });
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            done.call((Retained::as_ptr(&url).cast_mut(),));
            say(&format!("Downloading {}…", file_name(&path)));
        }

        #[unsafe(method(downloadDidFinish:))]
        fn finished(&self, download: &WKDownload) {
            if let Some(path) = change(download, |item| item.state = State::Done) {
                say(&format!("Saved {} to Downloads.", file_name(&path)));
            }
        }

        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn failed(&self, download: &WKDownload, error: &NSError, _resume: Option<&NSData>) {
            let reason = error.localizedDescription().to_string();
            if let Some(path) = change(download, |item| item.state = State::Failed(reason.clone())) {
                discard(&path);
                say(&format!("Download failed: {reason}"));
            }
        }
    }
);

impl Saver {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }
}

/// Takes charge of a download WebKit has just started.
pub fn begin(download: &WKDownload, private: bool) {
    // SAFETY: WebKit holds the delegate weakly, and SAVER lives as long as the app.
    SAVER.with(|s| unsafe { download.setDelegate(Some(ProtocolObject::from_ref(&**s))) });
    ITEMS.with(|i| {
        i.borrow_mut().push(Item {
            id: NEXT.with(|n| n.replace(n.get() + 1)),
            state: State::Running(download.retain()),
            path: PathBuf::new(),
            site: String::new(),
            time: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            private,
        })
    });
    changed();
    if !TICKING.with(|t| t.replace(true)) {
        let tick = RcBlock::new(|timer: ptr::NonNull<NSTimer>| {
            if running() == 0 {
                TICKING.with(|t| t.set(false));
                // SAFETY: the run loop passes its own live timer.
                return unsafe { timer.as_ref() }.invalidate();
            }
            show_progress();
        });
        // SAFETY: the block is only called on this thread.
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.5, true, &tick) };
    }
}

pub fn running() -> usize {
    ITEMS.with(|i| i.borrow().iter().filter(|i| matches!(i.state, State::Running(_))).count())
}

/// Forgets everything that isn't still running. The files stay.
pub fn clear() {
    forget(|_| true);
}

/// Private downloads leave the list when the last private window closes.
pub fn forget_private() {
    forget(|item| item.private);
}

fn forget(which: impl Fn(&Item) -> bool) {
    ITEMS.with(|i| i.borrow_mut().retain(|item| matches!(item.state, State::Running(_)) || !which(item)));
    changed();
}

/// Does what a link on the downloads page asks for. False if it isn't one.
pub fn act(url: &str) -> bool {
    let Some(rest) = url.strip_prefix(URL).and_then(|r| r.strip_prefix('/')) else { return false };
    let Some(rest) = KEY.with(|k| rest.strip_suffix(&format!("?{k:x}"))) else { return false };
    let Some((verb, id)) = rest.split_once('/') else { return false };
    if verb == "clear" {
        clear();
        return true;
    }
    let found = ITEMS.with(|i| {
        let mut items = i.borrow_mut();
        let at = items.iter().position(|i| id.parse() == Ok(i.id))?;
        if verb == "remove" {
            items.remove(at);
            return Some((PathBuf::new(), None));
        }
        let item = &mut items[at];
        let task = match &item.state {
            State::Running(d) if verb == "cancel" => Some(d.clone()),
            _ => None,
        };
        if task.is_some() {
            item.state = State::Cancelled;
        }
        Some((item.path.clone(), task))
    });
    let Some((path, task)) = found else { return true };
    let file = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    match verb {
        "cancel" => {
            if let Some(task) = task {
                let done = RcBlock::new(move |_: *mut NSData| discard(&path));
                // SAFETY: the block is only called on the main thread.
                unsafe { task.cancel(Some(&done)) };
            }
            changed();
        }
        "remove" => changed(),
        "open" | "show" if !path.exists() => say("That file has been moved or deleted."),
        "open" => {
            if !NSWorkspace::sharedWorkspace().openURL(&file) {
                say("No app on this Mac can open that file.");
            }
        }
        "show" => NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file])),
        _ => {}
    }
    true
}

/// The ferrite://downloads page. Only private windows show private downloads.
pub fn page(private: bool) -> String {
    let body = format!("<main class=downloads>{}</main>", rows(private));
    pages::page("Downloads", "plain", &body, "")
}

fn rows(private: bool) -> String {
    let link = |verb: &str, id: usize, text: &str| {
        KEY.with(|k| format!("<a href='{URL}/{verb}/{id}?{k:x}'>{text}</a>"))
    };
    ITEMS.with(|items| {
        let items = items.borrow();
        let rows: Vec<String> = items
            .iter()
            .rev()
            .filter(|i| private || !i.private)
            .map(|item| {
                let id = item.id;
                let name = if item.path.as_os_str().is_empty() { "Starting…".into() } else { file_name(&item.path) };
                let (bar, links) = match &item.state {
                    State::Running(_) => ("<progress max=1></progress>", link("cancel", id, "Cancel")),
                    State::Done if item.path.exists() => {
                        ("", link("open", id, "Open") + &link("show", id, "Show in Finder"))
                    }
                    _ => ("", link("remove", id, "Remove")),
                };
                format!(
                    "<li id=d{id}><div><b>{}</b><span>{}</span>{bar}</div>{links}</li>",
                    pages::escape(&name),
                    pages::escape(&status(item))
                )
            })
            .collect();
        if rows.is_empty() {
            return "<header><h1>Downloads</h1></header><p>Files you download will be listed here. They're saved in your Downloads folder.</p>".into();
        }
        let clear = link("clear", 0, "Clear list");
        format!("<header><h1>Downloads</h1>{clear}</header><ul>{}</ul>", rows.concat())
    })
}

fn status(item: &Item) -> String {
    let from = if item.site.is_empty() { String::new() } else { format!(" from {}", item.site) };
    match &item.state {
        State::Running(d) => match progress(d) {
            (done, Some(total)) => format!("{} of {}{from}", size(done), size(total)),
            (done, None) => format!("{}{from}", size(done)),
        },
        State::Done => match std::fs::metadata(&item.path) {
            Ok(m) => format!("{}{from}", size(m.len() as i64)),
            Err(_) => "Moved or deleted".into(),
        },
        State::Failed(reason) => format!("Failed: {reason}"),
        State::Cancelled => "Cancelled".into(),
    }
}

/// Bytes so far, and in total if the site said.
fn progress(download: &WKDownload) -> (i64, Option<i64>) {
    let p = download.progress();
    (p.completedUnitCount(), Some(p.totalUnitCount()).filter(|t| *t > 0))
}

fn size(bytes: i64) -> String {
    let mut n = bytes.max(0) as f64;
    if n < 1000.0 {
        return if bytes == 1 { "1 byte".into() } else { format!("{n} bytes") };
    }
    for unit in ["KB", "MB", "GB"] {
        n /= 1000.0;
        if n < 999.5 || unit == "GB" {
            return format!("{n:.*} {unit}", usize::from(n < 10.0));
        }
    }
    unreachable!()
}

/// Updates the item and everything showing it. None if it was cancelled.
fn change(download: &WKDownload, f: impl FnOnce(&mut Item)) -> Option<PathBuf> {
    let path = ITEMS.with(|i| {
        let mut items = i.borrow_mut();
        let item = items.iter_mut().find(|i| matches!(&i.state, State::Running(d) if ptr::eq(&**d, download)))?;
        f(item);
        Some(item.path.clone())
    });
    changed();
    if app::tabs().iter().all(|t| !t.is_private()) && ITEMS.with(|i| i.borrow().iter().any(is_finished_private)) {
        forget_private();
    }
    path
}

fn is_finished_private(item: &Item) -> bool {
    item.private && !matches!(item.state, State::Running(_))
}

/// Saves the list, and redraws it in the tabs that show it.
fn changed() {
    let done: Vec<Entry> = ITEMS.with(|i| {
        let items = i.borrow();
        let done = items.iter().filter(|i| !i.private && matches!(i.state, State::Done));
        done.map(|i| Entry { time: i.time, url: i.path.to_string_lossy().into(), title: i.site.clone() }).collect()
    });
    let recent = &done[done.len().saturating_sub(MAX_SAVED)..];
    if let Err(e) = store::write(&Store::default_dir().join(SAVED), recent) {
        eprintln!("ferrite: cannot save {SAVED}: {e}");
    }
    for tab in app::tabs().iter().filter(|t| t.url().starts_with(URL)) {
        // Rust's escapes for text in quotes are valid JavaScript too.
        tab.run_script(&format!(
            "document.body.classList.add('filtering');document.querySelector('main').innerHTML={:?}",
            rows(tab.is_private())
        ));
    }
    show_progress();
}

/// Moves the bars without replacing the links, which could be mid-click.
fn show_progress() {
    let script: String = ITEMS.with(|i| {
        let items = i.borrow();
        let moving = items.iter().filter_map(|i| match &i.state {
            State::Running(d) => Some((i, progress(d))),
            _ => None,
        });
        moving
            .map(|(item, (done, total))| {
                let value = total.map_or(String::new(), |t| format!("r.querySelector('progress').value={};", done as f64 / t as f64));
                format!("{{const r=document.querySelector('#d{}');if(r){{r.querySelector('span').textContent={:?};{value}}}}}", item.id, status(item))
            })
            .collect()
    });
    if !script.is_empty() {
        for tab in app::tabs().iter().filter(|t| t.url().starts_with(URL)) {
            tab.run_script(&script);
        }
    }
}

fn saved() -> Vec<Item> {
    let entries = store::read(&Store::default_dir().join(SAVED));
    let skip = entries.len().saturating_sub(MAX_SAVED);
    let item = |(id, e): (usize, Entry)| Item { id, state: State::Done, path: e.url.into(), site: e.title, time: e.time, private: false };
    entries.into_iter().skip(skip).enumerate().map(item).collect()
}

fn say(message: &str) {
    if let Some(tab) = MainThreadMarker::new().and_then(app::current) {
        tab.say(message);
    }
}

/// Removes what arrived of a file that will never be complete.
fn discard(path: &Path) {
    if !path.as_os_str().is_empty() {
        let _ = std::fs::remove_file(path);
    }
}

pub fn downloads_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("Downloads")
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A path in `dir` that isn't used yet: "a.pdf", then "a 2.pdf", and so on.
fn free_path(dir: PathBuf, suggested: &str) -> PathBuf {
    let name = suggested.replace(|c: char| c == '/' || c == ':' || c.is_control(), "-");
    let name = name.trim_start_matches('.');
    let name = if name.is_empty() { "download" } else { name };
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    // A download that has only just started may not have made its file yet.
    let taken = |path: &PathBuf| {
        path.exists()
            || ITEMS.with(|i| i.borrow().iter().any(|i| i.path == *path && matches!(i.state, State::Running(_))))
    };
    let mut path = dir.join(name);
    let mut n = 2;
    while taken(&path) {
        path = dir.join(format!("{stem} {n}{ext}"));
        n += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_never_overwrite_or_escape() {
        let dir = std::env::temp_dir().join(format!("ferrite-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.pdf"), "").unwrap();
        ITEMS.with(|i| i.replace(Vec::new()));
        assert_eq!(free_path(dir.clone(), "a.pdf"), dir.join("a 2.pdf"));
        assert_eq!(free_path(dir.clone(), "../../x"), dir.join("-..-x"));
        assert_eq!(free_path(dir.clone(), "a\tb\n.txt"), dir.join("a-b-.txt"));
        assert_eq!(free_path(dir.clone(), ""), dir.join("download"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn links_need_the_key() {
        let key = KEY.with(|k| *k);
        assert!(!act("ferrite://downloads"));
        assert!(!act("ferrite://downloads/open/1"));
        assert!(!act("ferrite://downloads/open/1?0"));
        assert!(!act(&format!("https://a.com/open/1?{key:x}")));
        assert!(act(&format!("ferrite://downloads/open/99999?{key:x}")));
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(
            [0, 1, 999, 1500, 25_000, 999_900, 1_250_000_000].map(size),
            ["0 bytes", "1 byte", "999 bytes", "1.5 KB", "25 KB", "1.0 MB", "1.2 GB"]
        );
    }
}
