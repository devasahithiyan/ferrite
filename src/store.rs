//! History, bookmarks and the last session, kept as tab-separated text files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io, mem};

const MAX_HISTORY: usize = 5000;
const HISTORY: &str = "history.tsv";
const BOOKMARKS: &str = "bookmarks.tsv";

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub time: u64,
    pub url: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub url: String,
    pub title: String,
    pub bookmark: bool,
}

pub struct Store {
    dir: PathBuf,
    /// Each app keeps its own open tabs. History and bookmarks are shared.
    session: &'static str,
    /// Oldest first.
    pub history: Vec<Entry>,
    pub bookmarks: Vec<Entry>,
    /// The files' times and sizes when last read or written.
    seen: [Stamp; 2],
    /// Titles that have changed since history was saved.
    unsaved: bool,
    /// Address and title of all history, then all bookmarks, in lower case.
    /// Empty when out of date.
    folded: Vec<(String, String)>,
}

type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let m = fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

impl Store {
    pub fn open(dir: PathBuf) -> Store {
        Store::open_named(dir, "session.tsv")
    }

    pub fn open_named(dir: PathBuf, session: &'static str) -> Store {
        if let Err(e) = fs::create_dir_all(&dir) {
            eprintln!("ferrite: cannot create {}: {e}", dir.display());
        }
        let (history, bookmarks) = (Vec::new(), Vec::new());
        let mut store =
            Store { dir, session, history, bookmarks, seen: [None; 2], unsaved: false, folded: Vec::new() };
        store.refresh();
        store
    }

    pub fn default_dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("FERRITE_DATA_DIR") {
            return dir.into();
        }
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        home.join("Library/Application Support/Ferrite")
    }

    /// Picks up what the other version of Ferrite saved, so neither undoes the
    /// other's changes.
    fn refresh(&mut self) {
        for (n, name) in [HISTORY, BOOKMARKS].into_iter().enumerate() {
            let path = self.dir.join(name);
            let now = stamp(&path);
            if now != self.seen[n] {
                *(if n == 0 { &mut self.history } else { &mut self.bookmarks }) = read(&path);
                self.seen[n] = now;
                self.folded.clear();
            }
        }
    }

    fn save_history(&mut self) {
        self.save(HISTORY, &self.history);
        self.seen[0] = stamp(&self.dir.join(HISTORY));
        self.unsaved = false;
        self.folded.clear();
    }

    fn save_bookmarks(&mut self) {
        self.save(BOOKMARKS, &self.bookmarks);
        self.seen[1] = stamp(&self.dir.join(BOOKMARKS));
        self.folded.clear();
    }

    /// Saves titles that `retitle` has changed.
    pub fn flush(&mut self) {
        if mem::take(&mut self.unsaved) {
            self.save_history();
        }
    }

    pub fn visit(&mut self, url: &str, title: &str) {
        self.refresh();
        // A reload updates the latest entry instead of adding another.
        if self.history.last().map_or(false, |e| e.url == url) {
            self.history.pop();
        }
        self.history.push(entry(url, title));
        let extra = self.history.len().saturating_sub(MAX_HISTORY);
        self.history.drain(..extra);
        self.save_history();
    }

    /// Page titles can arrive after the visit was recorded, or change later.
    /// Some pages change theirs every second, so call `flush` to save them.
    pub fn retitle(&mut self, url: &str, title: &str) {
        self.refresh();
        let new = entry(url, title);
        let found = self.history.iter_mut().rev().take(50).find(|e| e.url == new.url);
        if let Some(e) = found.filter(|e| !new.title.is_empty() && e.title != new.title) {
            e.title = new.title;
            self.unsaved = true;
            self.folded.clear();
        }
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        self.save_history();
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|b| b.url == url)
    }

    /// Returns whether the page is bookmarked afterwards.
    pub fn toggle_bookmark(&mut self, url: &str, title: &str) -> bool {
        self.refresh();
        let before = self.bookmarks.len();
        self.bookmarks.retain(|b| b.url != url);
        let added = self.bookmarks.len() == before;
        if added {
            self.bookmarks.push(entry(url, title));
        }
        self.save_bookmarks();
        added
    }

    /// Adds web pages that aren't bookmarked yet, given as address and title.
    /// Returns how many that was.
    pub fn add_bookmarks(&mut self, pages: Vec<(String, String)>) -> usize {
        self.refresh();
        let before = self.bookmarks.len();
        for (url, title) in pages {
            let web = url.starts_with("https://") || url.starts_with("http://");
            if web && !self.is_bookmarked(&url) {
                self.bookmarks.push(entry(&url, &title));
            }
        }
        self.save_bookmarks();
        self.bookmarks.len() - before
    }

    /// Most recent distinct pages, newest first.
    pub fn recent(&self, limit: usize) -> Vec<&Entry> {
        let mut seen = std::collections::HashSet::new();
        self.history.iter().rev().filter(|e| seen.insert(&e.url)).take(limit).collect()
    }

    /// Gets ready for `suggest`, so that the first letter typed isn't slow.
    pub fn prepare(&mut self) {
        if self.folded.is_empty() {
            let all = self.history.iter().chain(&self.bookmarks);
            self.folded = all.map(|e| (bare(&e.url).to_lowercase(), e.title.to_lowercase())).collect();
        }
    }

    /// Saved pages matching everything typed, best first: how well it matches,
    /// then bookmarks, then how often it was visited, then how recently.
    pub fn suggest(&mut self, typed: &str, limit: usize) -> Vec<Suggestion> {
        self.prepare();
        let typed = typed.trim().to_lowercase();
        let words: Vec<&str> = bare(&typed).split_whitespace().collect();
        if words.is_empty() {
            return Vec::new();
        }
        // For each address: how well it ranks, and where its latest title is.
        let mut found: HashMap<&str, ((u8, bool, usize, usize), Option<&Entry>)> = HashMap::new();
        let saved = self.bookmarks.iter().map(|e| (e, true));
        let all = self.history.iter().map(|e| (e, false)).chain(saved).zip(&self.folded);
        for (at, ((e, bookmark), (address, title))) in all.enumerate() {
            if !words.iter().all(|w| address.contains(w) || title.contains(w)) {
                continue;
            }
            let quality = if address.starts_with(words[0]) {
                2
            } else {
                u8::from(title.split_whitespace().any(|t| t.starts_with(words[0])))
            };
            let (rank, titled) = found.entry(&e.url).or_default();
            if !e.title.is_empty() {
                *titled = Some(e);
            }
            *rank = (rank.0.max(quality), rank.1 | bookmark, rank.2 + 1, at);
        }
        let mut found: Vec<_> = found.into_iter().collect();
        found.sort_unstable_by(|a, b| b.1 .0.cmp(&a.1 .0));
        let suggestion = |(url, (rank, titled)): (&str, ((u8, bool, usize, usize), Option<&Entry>))| Suggestion {
            url: url.into(),
            title: titled.map(|e| e.title.clone()).unwrap_or_default(),
            bookmark: rank.1,
        };
        found.into_iter().take(limit).map(suggestion).collect()
    }

    /// The tab in front is the one with the latest time.
    pub fn save_session(&self, tabs: &[Entry]) {
        self.save(self.session, tabs);
    }

    pub fn session(&self) -> Vec<Entry> {
        read(&self.dir.join(self.session))
    }

    fn save(&self, name: &str, entries: &[Entry]) {
        if let Err(e) = write(&self.dir.join(name), entries) {
            eprintln!("ferrite: cannot save {name}: {e}");
        }
    }
}

/// An address without the parts people don't type.
pub fn bare(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.strip_prefix("www.").unwrap_or(rest)
}

pub fn entry(url: &str, title: &str) -> Entry {
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ").trim().to_string();
    let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    Entry { time, url: clean(url), title: clean(title) }
}

pub fn read(path: &Path) -> Vec<Entry> {
    let text = fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            Some(Entry {
                time: parts.next()?.parse().ok()?,
                url: parts.next()?.to_string(),
                title: parts.next()?.to_string(),
            })
        })
        .collect()
}

/// Writes to a temporary file first so a crash cannot truncate the real one.
pub fn write(path: &Path, entries: &[Entry]) -> io::Result<()> {
    let text: String =
        entries.iter().map(|e| format!("{}\t{}\t{}\n", e.time, e.url, e.title)).collect();
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ferrite-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn survives_reopening() {
        let dir = temp("reopen");
        let mut s = Store::open(dir.clone());
        s.visit("https://a.com/", "A\ttab\nline");
        s.visit("https://b.com/", "B");
        s.visit("https://b.com/", "");
        s.retitle("https://b.com/", "B again");
        s.retitle("https://b.com/", "");
        s.retitle("https://never-visited.com/", "X");
        assert!(s.toggle_bookmark("https://a.com/", "A"));
        s.save_session(&[entry("https://a.com/", "A"), entry("ferrite://home", "")]);

        s.flush();
        let mut s = Store::open(dir.clone());
        assert_eq!(s.history.len(), 2);
        assert_eq!(s.history[0].title, "A tab line");
        assert_eq!(s.recent(1)[0].title, "B again");
        let urls: Vec<String> = s.session().into_iter().map(|e| e.url).collect();
        assert_eq!(urls, ["https://a.com/", "ferrite://home"]);
        assert!(s.is_bookmarked("https://a.com/"));
        assert!(!s.toggle_bookmark("https://a.com/", "A"));
        s.clear_history();
        let s = Store::open(dir.clone());
        assert!(s.history.is_empty() && s.bookmarks.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn two_apps_share_history_and_bookmarks() {
        let dir = temp("share");
        let mut a = Store::open(dir.clone());
        let mut b = Store::open_named(dir.clone(), "other.tsv");
        a.toggle_bookmark("https://a.com/", "A");
        b.toggle_bookmark("https://b.com/", "B");
        a.visit("https://a.com/", "A");
        b.visit("https://b.com/", "B");
        a.save_session(&[entry("https://a.com/", "")]);
        let s = Store::open(dir.clone());
        assert_eq!((s.history.len(), s.bookmarks.len()), (2, 2));
        assert!(b.session().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recent_has_no_duplicates() {
        let dir = temp("recent");
        let mut s = Store::open(dir.clone());
        for u in ["a", "b", "a", "c"] {
            s.visit(u, "");
        }
        let urls: Vec<_> = s.recent(9).iter().map(|e| e.url.as_str()).collect();
        assert_eq!(urls, ["c", "a", "b"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn titles_are_saved_together() {
        let dir = temp("titles");
        let mut s = Store::open(dir.clone());
        s.visit("https://a.com/", "Old");
        s.retitle("https://a.com/", "New");
        assert_eq!(s.suggest("new", 5).len(), 1);
        assert_eq!(Store::open(dir.clone()).history[0].title, "Old");
        s.flush();
        assert_eq!(Store::open(dir.clone()).history[0].title, "New");
        s.clear_history();
        assert!(s.suggest("new", 5).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn suggestions_are_ranked_and_unique() {
        let dir = temp("suggest");
        let mut s = Store::open(dir.clone());
        s.visit("https://news.example/rust", "Daily news");
        s.visit("https://www.rust-lang.org/", "Rust");
        s.visit("https://other.example/", "Nothing");
        s.visit("https://www.rust-lang.org/", "Rust");
        s.toggle_bookmark("https://blog.example/", "Rust blog");
        let urls = |s: &mut Store, q: &str| s.suggest(q, 9).into_iter().map(|x| x.url).collect::<Vec<_>>();
        assert_eq!(
            urls(&mut s, "Rust"),
            ["https://www.rust-lang.org/", "https://blog.example/", "https://news.example/rust"]
        );
        assert_eq!(urls(&mut s, "rust daily"), ["https://news.example/rust"]);
        assert_eq!(urls(&mut s, "https://www.rust-l"), ["https://www.rust-lang.org/"]);
        assert!(s.suggest("blog", 1)[0].bookmark);
        assert!(urls(&mut s, "  ").is_empty() && urls(&mut s, "zebra").is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
