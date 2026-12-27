//! History, bookmarks and the last session, kept as tab-separated text files.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};

const MAX_HISTORY: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub time: u64,
    pub url: String,
    pub title: String,
}

pub struct Store {
    dir: PathBuf,
    /// Oldest first.
    pub history: Vec<Entry>,
    pub bookmarks: Vec<Entry>,
}

impl Store {
    pub fn open(dir: PathBuf) -> Store {
        if let Err(e) = fs::create_dir_all(&dir) {
            eprintln!("ferrite: cannot create {}: {e}", dir.display());
        }
        let history = read(&dir.join("history.tsv"));
        let bookmarks = read(&dir.join("bookmarks.tsv"));
        Store { dir, history, bookmarks }
    }

    pub fn default_dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("FERRITE_DATA_DIR") {
            return dir.into();
        }
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        home.join("Library/Application Support/Ferrite")
    }

    pub fn visit(&mut self, url: &str, title: &str) {
        // A reload updates the latest entry instead of adding another.
        if self.history.last().map_or(false, |e| e.url == url) {
            self.history.pop();
        }
        self.history.push(entry(url, title));
        let extra = self.history.len().saturating_sub(MAX_HISTORY);
        self.history.drain(..extra);
        self.save("history.tsv", &self.history);
    }

    /// Page titles can arrive after the visit was recorded, or change later.
    pub fn retitle(&mut self, url: &str, title: &str) {
        let new = entry(url, title);
        let found = self.history.iter_mut().rev().take(50).find(|e| e.url == new.url);
        if let Some(e) = found.filter(|e| !new.title.is_empty() && e.title != new.title) {
            e.title = new.title;
            self.save("history.tsv", &self.history);
        }
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        self.save("history.tsv", &self.history);
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|b| b.url == url)
    }

    /// Returns whether the page is bookmarked afterwards.
    pub fn toggle_bookmark(&mut self, url: &str, title: &str) -> bool {
        let before = self.bookmarks.len();
        self.bookmarks.retain(|b| b.url != url);
        let added = self.bookmarks.len() == before;
        if added {
            self.bookmarks.push(entry(url, title));
        }
        self.save("bookmarks.tsv", &self.bookmarks);
        added
    }

    /// Most recent distinct pages, newest first.
    pub fn recent(&self, limit: usize) -> Vec<&Entry> {
        let mut seen = std::collections::HashSet::new();
        self.history.iter().rev().filter(|e| seen.insert(&e.url)).take(limit).collect()
    }

    pub fn save_session(&self, urls: &[String]) {
        let entries: Vec<Entry> = urls.iter().map(|u| entry(u, "")).collect();
        self.save("session.tsv", &entries);
    }

    pub fn session(&self) -> Vec<String> {
        read(&self.dir.join("session.tsv")).into_iter().map(|e| e.url).collect()
    }

    fn save(&self, name: &str, entries: &[Entry]) {
        if let Err(e) = write(&self.dir.join(name), entries) {
            eprintln!("ferrite: cannot save {name}: {e}");
        }
    }
}

fn entry(url: &str, title: &str) -> Entry {
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ").trim().to_string();
    let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    Entry { time, url: clean(url), title: clean(title) }
}

fn read(path: &Path) -> Vec<Entry> {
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
fn write(path: &Path, entries: &[Entry]) -> io::Result<()> {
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
        s.save_session(&["https://a.com/".into(), "ferrite://home".into()]);

        let mut s = Store::open(dir.clone());
        assert_eq!(s.history.len(), 2);
        assert_eq!(s.history[0].title, "A tab line");
        assert_eq!(s.recent(1)[0].title, "B again");
        assert_eq!(s.session(), ["https://a.com/", "ferrite://home"]);
        assert!(s.is_bookmarked("https://a.com/"));
        assert!(!s.toggle_bookmark("https://a.com/", "A"));
        s.clear_history();
        let s = Store::open(dir.clone());
        assert!(s.history.is_empty() && s.bookmarks.is_empty());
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
}
