//! Brings bookmarks and passwords over from other browsers.

use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::MainThreadMarker;
use objc2_app_kit::*;
use objc2_foundation::*;

use crate::{app, keychain, passwords};

/// Chrome's own bookmarks file, if Chrome is used on this Mac.
pub fn chrome_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(home.join("Library/Application Support/Google/Chrome/Default/Bookmarks")).filter(|p| p.exists())
}

pub fn chrome_bookmarks() {
    let found = chrome_file().and_then(|p| std::fs::read(p).ok()).map(|b| from_chrome(&b)).unwrap_or_default();
    add_bookmarks(found);
}

pub fn bookmarks_file(mtm: MainThreadMarker) {
    if let Some(text) = choose("Choose the bookmarks file you exported.", mtm).and_then(|p| read(&p)) {
        add_bookmarks(from_html(&text));
    }
}

fn add_bookmarks(found: Vec<(String, String)>) {
    let total = found.len();
    let added = app::with_store(|s| s.add_bookmarks(found));
    app::say(&match (total, added) {
        (0, _) => "No bookmarks were found.".to_string(),
        (_, 0) => "You already have all of those bookmarks.".into(),
        (_, 1) => "Added 1 bookmark.".into(),
        (_, n) => format!("Added {n} bookmarks."),
    });
}

pub fn passwords_file(mtm: MainThreadMarker) {
    let Some(path) = choose("Choose the passwords file you exported. It ends in .csv.", mtm) else { return };
    let Some(text) = read(&path) else { return };
    let (added, kept, failed) = add_passwords(&text);
    if added + kept + failed == 0 {
        return app::say("No passwords were found in that file.");
    }
    let mut result = format!("Added {added} to your Keychain.");
    if kept > 0 {
        result += &format!(" {kept} were left alone, because Ferrite already has a password for that account.");
    }
    if failed > 0 {
        result += &format!(" {failed} couldn't be saved.");
    }
    let alert = NSAlert::new(mtm);
    alert.setMessageText(ns_string!("Move the passwords file to the Trash?"));
    alert.setInformativeText(&NSString::from_str(&format!(
        "{result}\n\nAnyone who opens the file can read every password in it. Empty the Trash afterwards to remove it completely."
    )));
    alert.addButtonWithTitle(ns_string!("Move to Trash"));
    alert.addButtonWithTitle(ns_string!("Keep File"));
    if alert.runModal() == NSAlertFirstButtonReturn {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        if NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None).is_err() {
            app::say("The file couldn't be moved to the Trash. Delete it yourself.");
        }
    }
    app::refresh(passwords::URL);
}

/// How many were added, already there, and refused by the Keychain. A password
/// Ferrite already has is never replaced, since the file may be older.
pub fn add_passwords(text: &str) -> (usize, usize, usize) {
    let mut have = keychain::accounts();
    let (mut added, mut kept, mut failed) = (0, 0, 0);
    for (site, user, password) in from_csv(text) {
        let account = (site, user);
        if have.contains(&account) {
            kept += 1;
        } else if keychain::save(&account.0, &account.1, &password) {
            added += 1;
            have.push(account);
        } else {
            failed += 1;
        }
    }
    (added, kept, failed)
}

fn choose(message: &str, mtm: MainThreadMarker) -> Option<PathBuf> {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setMessage(Some(&NSString::from_str(message)));
    panel.setPrompt(Some(ns_string!("Import")));
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    panel.URLs().firstObject()?.path().map(|p| p.to_string().into())
}

fn read(path: &PathBuf) -> Option<String> {
    let text = std::fs::read(path).ok().map(|b| String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_string());
    if text.is_none() {
        app::say("That file couldn't be read.");
    }
    text
}

/// Address and title of each bookmark in Chrome's file, folders flattened.
pub fn from_chrome(json: &[u8]) -> Vec<(String, String)> {
    fn text(d: &NSDictionary, key: &str) -> Option<String> {
        let value: Retained<AnyObject> = d.objectForKey(&NSString::from_str(key))?;
        value.downcast::<NSString>().ok().map(|s| s.to_string())
    }
    fn walk(value: Retained<AnyObject>, found: &mut Vec<(String, String)>) {
        let value = match value.downcast::<NSArray>() {
            Ok(list) => return list.iter().for_each(|v| walk(v, found)),
            Err(other) => other,
        };
        let Ok(d) = value.downcast::<NSDictionary>() else { return };
        match text(&d, "url") {
            Some(url) => found.push((url, text(&d, "name").unwrap_or_default())),
            // The order here matches Chrome's: the bar, then the rest.
            None => ["roots", "bookmark_bar", "other", "synced", "children"]
                .iter()
                .filter_map(|key| d.objectForKey(&NSString::from_str(key)))
                .for_each(|v| walk(v, found)),
        }
    }
    let mut found = Vec::new();
    let data = NSData::with_bytes(json);
    if let Ok(all) = NSJSONSerialization::JSONObjectWithData_options_error(&data, NSJSONReadingOptions::empty()) {
        walk(all, &mut found);
    }
    found
}

/// The same from the HTML file that every browser can export.
pub fn from_html(html: &str) -> Vec<(String, String)> {
    // Same length as the original, so positions in one fit the other.
    let lower = html.to_ascii_lowercase();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = lower[at..].find("<a ").map(|n| at + n) {
        let Some(open) = lower[start..].find('>').map(|n| start + n) else { break };
        let Some(close) = lower[open..].find("</a>").map(|n| open + n) else { break };
        at = close;
        if let Some(from) = lower[start..open].find("href=\"").map(|n| start + n + 6) {
            if let Some(url) = html[from..open].split('"').next() {
                found.push((unescape(url), unescape(html[open + 1..close].trim())));
            }
        }
    }
    found
}

fn unescape(s: &str) -> String {
    let pairs = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&#x27;", "'"), ("&amp;", "&")];
    // "&amp;" goes last, so that "&amp;lt;" comes out as "&lt;".
    pairs.iter().fold(s.to_string(), |s, (from, to)| s.replace(from, to))
}

/// Site, username and password from the file Chrome, Safari, Firefox and most
/// password managers export. Their columns differ, so the first row decides.
fn from_csv(text: &str) -> Vec<(String, String, String)> {
    let mut rows = csv(text).into_iter();
    let Some(names) = rows.next() else { return Vec::new() };
    let column = |wanted: &[&str]| names.iter().position(|n| wanted.contains(&n.trim().to_ascii_lowercase().as_str()));
    let columns = (column(&["url", "login_uri"]), column(&["username", "login_username"]), column(&["password", "login_password"]));
    let (Some(url), Some(user), Some(password)) = columns else { return Vec::new() };
    rows.filter_map(|row| {
        let site = passwords::site_of(row.get(url)?.trim())?;
        let password = row.get(password)?.clone();
        (!password.is_empty()).then(|| (site, row.get(user).map_or("", |u| u.trim()).to_string(), password))
    })
    .collect()
}

fn csv(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell) = (Vec::new(), Vec::new(), String::new());
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            ',' if !quoted => row.push(std::mem::take(&mut cell)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    #[test]
    fn reads_chromes_file() {
        let json = r#"{"checksum":"x","roots":{"other":{"children":[{"name":"C","type":"url","url":"https://c.com/"}]},
            "bookmark_bar":{"children":[{"name":"A \"1\"","type":"url","url":"https://a.com/"},
            {"name":"Folder","type":"folder","children":[{"name":"B","type":"url","url":"https://b.com/"}]}]}}}"#;
        assert_eq!(from_chrome(json.as_bytes()), [s("https://a.com/", "A \"1\""), s("https://b.com/", "B"), s("https://c.com/", "C")]);
        assert!(from_chrome(b"not json").is_empty());
    }

    #[test]
    fn reads_exported_bookmarks() {
        let html = "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<DL><p><DT><H3>É</H3><DL><p>\n\
            <DT><A HREF=\"https://a.com/?x=1&amp;y=2\" ADD_DATE=\"1\">Tom &amp; J&#39;s</A>\n<DT><a href=\"https://b.com/\">B</a></DL><p><A HREF=\"x";
        assert_eq!(from_html(html), [s("https://a.com/?x=1&y=2", "Tom & J's"), s("https://b.com/", "B")]);
    }

    #[test]
    fn reads_exported_passwords() {
        let chrome = "name,url,username,password,note\r\na,https://www.a.com/login,me,\"p,\"\"1\nx\",\r\nb,android://k@com.b/,me,p,\nc,https://c.com:8443/,,p,\nd,https://d.com/,me,,\n";
        let row = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(from_csv(chrome), [row("www.a.com", "me", "p,\"1\nx"), row("c.com:8443", "", "p")]);
        let safari = "Title,URL,Username,Password,Notes,OTPAuth\na,https://a.com/,me,p,,";
        assert_eq!(from_csv(safari), [row("a.com", "me", "p")]);
        assert!(from_csv("one,two\n1,2").is_empty());
        assert!(from_csv("").is_empty());
    }
}
