//! HTML for the built-in ferrite:// pages.

use crate::store::{Entry, Store};
use std::time::{SystemTime, UNIX_EPOCH};

const STYLE: &str = r#"
:root{color-scheme:light dark;--bg:#f6f7f7;--fg:#1d2423;--dim:#5d6966;--line:#d9dedc;--hot:#a8431c}
@media(prefers-color-scheme:dark){:root{--bg:#1b1f1f;--fg:#e6eae8;--dim:#98a4a1;--line:#333a39;--hot:#f0936a}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 -apple-system,sans-serif}
main{max-width:680px;margin:0 auto;padding:72px 24px}
h1{font-size:28px;font-weight:650;letter-spacing:-.02em;margin:0 0 32px}
h2{font-size:15px;font-weight:600;margin:32px 0 6px}
p{color:var(--dim);margin:0 0 12px;overflow-wrap:anywhere}
ul{list-style:none;margin:0;padding:0}
li{border-top:1px solid var(--line)}
li a{display:flex;gap:16px;align-items:baseline;padding:9px 0;color:inherit;text-decoration:none}
li b{font-weight:500;flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
li span{color:var(--dim);font-size:13px;max-width:40%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
a:hover b{color:var(--hot)}
a:focus-visible{outline:2px solid var(--hot);outline-offset:2px}
.retry{color:var(--hot)}
"#;

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=en><meta charset=utf-8>\
         <meta http-equiv=Content-Security-Policy content=\"default-src 'none';style-src 'unsafe-inline'\">\
         <meta name=viewport content='width=device-width'>\
         <title>{title}</title><style>{STYLE}</style><main>{body}</main></html>"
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
fn list<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> String {
    let rows: String = entries
        .into_iter()
        .filter(|e| ["http://", "https://", "file://"].iter().any(|s| e.url.starts_with(s)))
        .map(|e| {
            let site = e.url.split("://").nth(1).unwrap_or(&e.url);
            let site = site.split('/').next().unwrap_or(site).trim_start_matches("www.");
            let title = if e.title.is_empty() { &e.url } else { &e.title };
            format!(
                "<li><a href=\"{}\"><b>{}</b><span>{}</span></a>",
                escape(&e.url),
                escape(title),
                escape(site)
            )
        })
        .collect();
    format!("<ul>{rows}</ul>")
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
    let mut body = String::new();
    if private {
        body.push_str("<h1>Private window</h1><p>Pages you visit here aren't added to history, and cookies are discarded when you close the window. Downloads and bookmarks are kept.</p>");
    } else {
        body.push_str("<h1>Ferrite</h1>");
    }
    if !store.bookmarks.is_empty() {
        body.push_str("<h2>Bookmarks</h2>");
        body.push_str(&list(&store.bookmarks));
    }
    if !private && !store.history.is_empty() {
        body.push_str("<h2>Recent</h2>");
        body.push_str(&list(store.recent(8)));
    }
    if store.bookmarks.is_empty() && (private || store.history.is_empty()) {
        body.push_str("<p>Type an address or a search above. Press ⌘D on a page to bookmark it, and it will show up here.</p>");
    }
    page("New Tab", &body)
}

fn bookmarks(store: &Store) -> String {
    let body = if store.bookmarks.is_empty() {
        "<p>No bookmarks yet. Press ⌘D on a page to add one.</p>".to_string()
    } else {
        list(&store.bookmarks)
    };
    page("Bookmarks", &format!("<h1>Bookmarks</h1>{body}"))
}

fn history(store: &Store) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut body = String::from("<h1>History</h1>");
    if store.history.is_empty() {
        body.push_str("<p>Pages you visit will be listed here.</p>");
    }
    let day = 86_400;
    let groups = [
        ("Last 24 hours", 0, day),
        ("Last 7 days", day, 7 * day),
        ("Older", 7 * day, u64::MAX),
    ];
    for (name, from, to) in groups {
        let rows: Vec<&Entry> = store
            .history
            .iter()
            .rev()
            .filter(|e| (from..to).contains(&now.saturating_sub(e.time)))
            .collect();
        if !rows.is_empty() {
            body.push_str(&format!("<h2>{name}</h2>{}", list(rows)));
        }
    }
    page("History", &body)
}

pub fn error(url: &str, reason: &str) -> String {
    let body = format!(
        "<h1>This page didn't load</h1><p>{}</p><p>{}</p><p><a class=retry href=\"{}\">Try again</a></p>",
        escape(reason),
        escape(url),
        escape(url)
    );
    page("Page didn't load", &body)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
