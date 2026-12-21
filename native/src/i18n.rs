// Interface text, from the same files as the web interface (src/locales/*.json).
// English is the source; other languages fall back to it key by key.
//
//   t("library.title")                              → "Library"
//   tv("library.savedWords", &[("count", 3.into())]) → "3 saved words"

use serde_json::Value;
use std::sync::{OnceLock, RwLock};

pub const LANGUAGES: [(&str, &str); 2] = [("en", "English"), ("zh-CN", "简体中文")];

struct Tables {
    en: Value,
    zh: Value,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| Tables {
        en: serde_json::from_str(include_str!("../../src/locales/en.json")).expect("en.json"),
        zh: serde_json::from_str(include_str!("../../src/locales/zh-CN.json")).expect("zh-CN.json"),
    })
}

static LOCALE: RwLock<&'static str> = RwLock::new("en");

pub fn locale() -> &'static str {
    *LOCALE.read().unwrap()
}

/// "system", "en" or "zh-CN".
pub fn set(setting: &str) {
    let l = match setting {
        "zh-CN" => "zh-CN",
        "en" => "en",
        _ => system(),
    };
    *LOCALE.write().unwrap() = l;
}

/// The system's interface language, if it is one we have.
fn system() -> &'static str {
    let mut tags: Vec<String> = Vec::new();
    for k in ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(k) {
            tags.extend(v.split(':').map(String::from));
        }
    }
    #[cfg(windows)]
    tags.extend(windows_locale());
    for t in tags {
        let t = t.to_lowercase().replace('_', "-");
        if t == "zh" || t.starts_with("zh-cn") || t.starts_with("zh-sg") || t.starts_with("zh-hans") {
            return "zh-CN";
        }
        if t.starts_with("zh") {
            continue;
        }
        if t.starts_with("en") {
            return "en";
        }
    }
    "en"
}

#[cfg(windows)]
fn windows_locale() -> Option<String> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultLocaleName(buf: *mut u16, len: i32) -> i32;
    }
    let mut buf = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

fn lookup<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    let mut node = tree;
    for part in key.split('.') {
        node = node.get(part)?;
    }
    (node.is_string() || node.get("other").is_some_and(Value::is_string)).then_some(node)
}

#[derive(Clone)]
pub enum Arg {
    S(String),
    N(i64),
}

impl From<&str> for Arg {
    fn from(s: &str) -> Self {
        Arg::S(s.to_string())
    }
}
impl From<String> for Arg {
    fn from(s: String) -> Self {
        Arg::S(s)
    }
}
impl From<&String> for Arg {
    fn from(s: &String) -> Self {
        Arg::S(s.clone())
    }
}
impl From<i64> for Arg {
    fn from(n: i64) -> Self {
        Arg::N(n)
    }
}
impl From<usize> for Arg {
    fn from(n: usize) -> Self {
        Arg::N(n as i64)
    }
}
impl From<i32> for Arg {
    fn from(n: i32) -> Self {
        Arg::N(n as i64)
    }
}

fn pick(v: &Value, loc: &str, count: Option<i64>) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    let other = v["other"].as_str().unwrap_or("");
    match count {
        // English: "one" for 1; Chinese has only "other"
        Some(1) if loc == "en" => v["one"].as_str().unwrap_or(other).to_string(),
        Some(0) => v["zero"].as_str().unwrap_or(other).to_string(),
        _ => other.to_string(),
    }
}

/// Text with {placeholders} filled in.
pub fn tv(key: &str, vars: &[(&str, Arg)]) -> String {
    let loc = locale();
    let t = tables();
    let tree = if loc == "zh-CN" { &t.zh } else { &t.en };
    let Some(v) = lookup(tree, key).or_else(|| lookup(&t.en, key)) else {
        return key.to_string();
    };
    let count = vars.iter().find(|(k, _)| *k == "count").and_then(|(_, a)| match a {
        Arg::N(n) => Some(*n),
        _ => None,
    });
    let mut s = pick(v, loc, count);
    for (k, a) in vars {
        let val = match a {
            Arg::S(s) => s.clone(),
            Arg::N(n) => n.to_string(),
        };
        s = s.replace(&format!("{{{k}}}"), &val);
    }
    s
}

pub fn t(key: &str) -> String {
    tv(key, &[])
}

/// Like tv, for a message with one {name} placeholder.
pub fn t1(key: &str, name: &str, value: impl Into<Arg>) -> String {
    tv(key, &[(name, value.into())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_up_and_fills() {
        set("en");
        assert_eq!(t("nav.library"), "Library");
        assert_eq!(t1("library.savedWords", "count", 1), "1 saved word");
        assert_eq!(t1("library.savedWords", "count", 3), "3 saved words");
        assert_eq!(t("no.such.key"), "no.such.key");
        set("zh-CN");
        assert_ne!(t("nav.library"), "Library");
        set("en");
    }
}

/// `tr!("key")` or `tr!("key", count = n, name = s)`.
#[macro_export]
macro_rules! tr {
    ($k:expr) => {
        $crate::i18n::t($k)
    };
    ($k:expr, $($n:ident = $v:expr),+ $(,)?) => {
        $crate::i18n::tv($k, &[$((stringify!($n), $crate::i18n::Arg::from($v))),+])
    };
}

/// The level's name ("levels.3" → "Learning").
pub fn level(l: i64) -> String {
    t(&format!("levels.{}", l.clamp(1, 5)))
}

/// A space between two sentences, except in Chinese.
pub fn gap() -> &'static str {
    if locale() == "zh-CN" { "" } else { " " }
}
