//! Saved passwords in the Mac's own Keychain, which encrypts them. Ferrite
//! never writes a password anywhere else.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::*;

#[link(name = "Security", kind = "framework")]
extern "C" {
    static kSecClass: &'static NSString;
    static kSecClassInternetPassword: &'static NSString;
    static kSecAttrSecurityDomain: &'static NSString;
    static kSecAttrServer: &'static NSString;
    static kSecAttrAccount: &'static NSString;
    static kSecAttrLabel: &'static NSString;
    static kSecValueData: &'static NSString;
    static kSecReturnData: &'static NSString;
    static kSecReturnAttributes: &'static NSString;
    static kSecMatchLimit: &'static NSString;
    static kSecMatchLimitAll: &'static NSString;
    fn SecItemAdd(item: &Query, result: *mut *mut AnyObject) -> i32;
    fn SecItemUpdate(query: &Query, changes: &Query) -> i32;
    fn SecItemCopyMatching(query: &Query, result: *mut *mut AnyObject) -> i32;
    fn SecItemDelete(query: &Query) -> i32;
}

type Query = NSMutableDictionary<NSString, AnyObject>;

const NOT_FOUND: i32 = -25300;
const DUPLICATE: i32 = -25299;

/// Marks the entries as Ferrite's, so it never lists or changes another app's.
const OWNER: &str = if cfg!(feature = "selftest") { "Ferrite self-test" } else { "Ferrite" };

fn put(query: &Query, key: &NSString, value: &AnyObject) {
    query.insert(key, value);
}

fn ours() -> Retained<Query> {
    let q = Query::new();
    // SAFETY: Security always provides these names.
    unsafe {
        put(&q, kSecClass, kSecClassInternetPassword);
        put(&q, kSecAttrSecurityDomain, &NSString::from_str(OWNER));
    }
    q
}

fn one(site: &str, user: &str) -> Retained<Query> {
    let q = ours();
    unsafe {
        put(&q, kSecAttrServer, &NSString::from_str(site));
        put(&q, kSecAttrAccount, &NSString::from_str(user));
    }
    q
}

fn copy(query: &Query) -> Option<Retained<AnyObject>> {
    let mut found = std::ptr::null_mut();
    // SAFETY: on success, `found` is an object that we now own.
    unsafe { (SecItemCopyMatching(query, &mut found) == 0).then(|| Retained::from_raw(found)).flatten() }
}

/// Every saved site and username. Doesn't read the passwords, so macOS doesn't
/// ask for permission.
pub fn accounts() -> Vec<(String, String)> {
    let q = ours();
    unsafe {
        put(&q, kSecMatchLimit, kSecMatchLimitAll);
        put(&q, kSecReturnAttributes, &NSNumber::new_bool(true));
    }
    let Some(list) = copy(&q).and_then(|l| l.downcast::<NSArray>().ok()) else { return Vec::new() };
    let text = |item: &NSDictionary, key: &NSString| {
        let value = item.objectForKey(key).and_then(|v| v.downcast::<NSString>().ok());
        value.map(|v| v.to_string()).unwrap_or_default()
    };
    let items = list.iter().filter_map(|i| i.downcast::<NSDictionary>().ok());
    let mut all: Vec<_> = items.map(|i| unsafe { (text(&i, kSecAttrServer), text(&i, kSecAttrAccount)) }).collect();
    all.sort();
    all
}

pub fn users(site: &str) -> Vec<String> {
    accounts().into_iter().filter(|(s, _)| s == site).map(|(_, user)| user).collect()
}

/// After Ferrite is rebuilt, macOS asks the user before this returns.
pub fn password(site: &str, user: &str) -> Option<String> {
    let q = one(site, user);
    unsafe { put(&q, kSecReturnData, &NSNumber::new_bool(true)) };
    let data = copy(&q)?.downcast::<NSData>().ok()?;
    String::from_utf8(data.to_vec()).ok()
}

/// Saves a password, replacing the one that was there.
pub fn save(site: &str, user: &str, password: &str) -> bool {
    let secret = NSData::with_bytes(password.as_bytes());
    let item = one(site, user);
    unsafe {
        put(&item, kSecValueData, &secret);
        put(&item, kSecAttrLabel, &NSString::from_str(&format!("{OWNER}: {site}")));
        let mut result = SecItemAdd(&item, std::ptr::null_mut());
        if result == DUPLICATE {
            let change = Query::new();
            put(&change, kSecValueData, &secret);
            result = SecItemUpdate(&one(site, user), &change);
        }
        if result != 0 {
            eprintln!("ferrite: the Keychain refused to save, with error {result}");
        }
        result == 0
    }
}

pub fn delete(site: &str, user: &str) -> bool {
    matches!(unsafe { SecItemDelete(&one(site, user)) }, 0 | NOT_FOUND)
}
