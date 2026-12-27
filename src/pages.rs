//! HTML for the built-in ferrite:// pages.

use crate::store::{bare, Entry, Store};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{SystemTime, UNIX_EPOCH};

const STYLE: &str = include_str!("pages.css");
const FILINGS: &str = include_str!("filings.js");
/// Staggers what's on screen; anything further down doesn't keep you waiting.
/// WebKit pauses hidden windows, which would leave a page there blank, so
/// those skip the entrance.
const ARRIVE: &str = "if(!document.hidden){document.body.classList.add('arrive');\
    [...document.querySelectorAll('h1,h2,p,li,.button')].slice(0,40).forEach((e,n)=>{e.classList.add('in');e.style.setProperty('--n',Math.min(n,14))})}";
const FILTER: &str = include_str!("filter.js");

thread_local! {
    /// In every link that does something, so a website can't make its own.
    static KEY: u64 = RandomState::new().build_hasher().finish();
}

/// A link on a built-in page that does something instead of going somewhere.
pub fn command_link(page: &str, verb: &str, id: usize, text: &str) -> String {
    KEY.with(|k| format!("<a href='{page}/{verb}/{id}?{k:x}'>{text}</a>"))
}

/// What such a link asks for, if `url` is one that `page` made.
pub fn command<'a>(url: &'a str, page: &str) -> Option<(&'a str, usize)> {
    let rest = url.strip_prefix(page)?.strip_prefix('/')?;
    let (verb, id) = KEY.with(|k| rest.strip_suffix(&format!("?{k:x}")))?.split_once('/')?;
    Some((verb, id.parse().ok()?))
}

/// `script` runs under a nonce, so nothing else on the page can.
pub fn page(title: &str, class: &str, body: &str, script: &str) -> String {
    let nonce = RandomState::new().build_hasher().finish();
    format!(
        "<!doctype html><html lang=en><meta charset=utf-8>\
         <meta http-equiv=Content-Security-Policy content=\"default-src 'none';style-src 'unsafe-inline';script-src 'nonce-{nonce:x}'\">\
         <meta name=viewport content='width=device-width'>\
         <title>{title}</title><style>{STYLE}</style><body class='{class}'>{body}\
         <script nonce={nonce:x}>{script}{ARRIVE}</script></html>"
    )
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Only web addresses become links, so a stored `javascript:` URL can't run.
fn linkable(e: &&Entry) -> bool {
    ["http://", "https://", "file://"].iter().any(|s| e.url.starts_with(s))
}

fn site(e: &Entry) -> &str {
    bare(&e.url).split('/').next().unwrap_or(&e.url)
}

fn name(e: &Entry) -> &str {
    if e.title.is_empty() { bare(&e.url) } else { &e.title }
}

fn list<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> String {
    let rows: String = entries
        .into_iter()
        .filter(linkable)
        .map(|e| {
            format!(
                "<li><a href=\"{}\"><b>{}</b><span>{}</span></a>",
                escape(&e.url),
                escape(name(e)),
                escape(site(e))
            )
        })
        .collect();
    format!("<ul class=list>{rows}</ul>")
}

/// Bookmarks as large targets, marked with the first letter of the site.
fn tiles(entries: &[Entry]) -> String {
    let rows: String = entries
        .iter()
        .filter(linkable)
        .map(|e| {
            let letter: String = site(e).chars().take(1).flat_map(char::to_uppercase).collect();
            format!(
                "<li><a href=\"{}\"><i aria-hidden=true>{}</i><b>{}</b></a>",
                escape(&e.url),
                escape(&letter),
                escape(name(e))
            )
        })
        .collect();
    format!("<ul class=tiles>{rows}</ul>")
}

/// The page for a ferrite:// address, or `None` if there is no such page.
pub fn internal(name: &str, store: &Store, private: bool) -> Option<String> {
    match name {
        "home" => Some(home(store, private)),
        "history" => Some(history(store)),
        "bookmarks" => Some(bookmarks(store)),
        _ => None,
    }
}

fn home(store: &Store, private: bool) -> String {
    let mut body = String::from("<canvas aria-hidden=true></canvas><main>");
    if private {
        body.push_str("<h1>Private window</h1><p>Pages you visit here stay out of your history, and cookies are deleted when you close the window. Downloads and bookmarks are kept.</p>");
    }
    if !store.bookmarks.is_empty() {
        body.push_str("<h2>Bookmarks</h2>");
        body.push_str(&tiles(&store.bookmarks));
    }
    if !private && !store.history.is_empty() {
        body.push_str("<h2>Recently visited</h2>");
        body.push_str(&list(store.recent(6)));
    }
    if !private && store.bookmarks.is_empty() && store.history.is_empty() {
        body.push_str("<h1>Where to?</h1><p>Type an address or a search in the bar above. Star a page to keep it here.</p>");
    }
    body.push_str("</main>");
    page("New Tab", if private { "home private" } else { "home" }, &body, FILINGS)
}

fn filterable(title: &str, kind: &str, body: &str) -> String {
    let body = format!(
        "<main><header><h1>{title}</h1><input type=search placeholder='Filter {kind}' aria-label='Filter {kind}'></header>{body}<p class=none hidden>Nothing matches.</p></main>"
    );
    page(title, "plain", &body, FILTER)
}

fn bookmarks(store: &Store) -> String {
    if store.bookmarks.is_empty() {
        return page("Bookmarks", "plain", "<main><h1>Bookmarks</h1><p>Click the star in the address bar, or press ⌘D, to bookmark a page.</p></main>", "");
    }
    filterable("Bookmarks", "bookmarks", &format!("<section>{}</section>", list(&store.bookmarks)))
}

fn history(store: &Store) -> String {
    if store.history.is_empty() {
        return page("History", "plain", "<main><h1>History</h1><p>Pages you visit will be listed here.</p></main>", "");
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let day = 86_400;
    let groups = [
        ("Last 24 hours", 0, day),
        ("Last 7 days", day, 7 * day),
        ("Older", 7 * day, u64::MAX),
    ];
    let mut body = String::new();
    for (name, from, to) in groups {
        let rows: Vec<&Entry> = store
            .history
            .iter()
            .rev()
            .filter(|e| (from..to).contains(&now.saturating_sub(e.time)))
            .collect();
        if !rows.is_empty() {
            body.push_str(&format!("<section><h2>{name}</h2>{}</section>", list(rows)));
        }
    }
    filterable("History", "history", &body)
}

pub fn error(url: &str, reason: &str) -> String {
    let body = format!(
        "<main><h1>This page didn't load</h1><p>{}</p><p class=url>{}</p><a class=button href=\"{}\">Try again</a></main>",
        escape(reason),
        escape(url),
        escape(url)
    );
    page("Page didn't load", "error", &body, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_need_the_key() {
        let key = KEY.with(|k| *k);
        assert_eq!(command("ferrite://a", "ferrite://a"), None);
        assert_eq!(command("ferrite://a/open/1", "ferrite://a"), None);
        assert_eq!(command("ferrite://a/open/1?0", "ferrite://a"), None);
        assert_eq!(command(&format!("https://a/open/1?{key:x}"), "ferrite://a"), None);
        assert_eq!(command(&format!("ferrite://b/open/1?{key:x}"), "ferrite://a"), None);
        assert_eq!(command(&format!("ferrite://a/open/1?{key:x}"), "ferrite://a"), Some(("open", 1)));
    }

    #[test]
    fn page_text_is_escaped_and_scripts_are_not_linked() {
        let e = |url: &str, title: &str| Entry { time: 0, url: url.into(), title: title.into() };
        let html = list(&[
            e("https://www.a.com/?q=\"><script>", "<script>alert(1)</script>"),
            e("javascript:alert(1)", "bad"),
        ]);
        assert!(!html.contains("<script>"));
        assert!(!html.contains("javascript:"));
        assert!(html.contains("<span>a.com</span>"));
        assert!(!error("https://x/<b>", "<i>").contains("<i>"));
        assert!(!tiles(&[e("https://<b>/", "<u>")]).contains("<u>"));
    }
}
