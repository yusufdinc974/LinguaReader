// Language names (in the interface language) and the guesses the web
// interface makes in src/lib/speech.ts.

/// code, English name, Chinese name, the language's own name (spoken as a voice sample)
const NAMES: &[(&str, &str, &str, &str)] = &[
    ("af", "Afrikaans", "南非荷兰语", "Afrikaans"),
    ("ar", "Arabic", "阿拉伯语", "العربية"),
    ("az", "Azerbaijani", "阿塞拜疆语", "azərbaycan"),
    ("be", "Belarusian", "白俄罗斯语", "беларуская"),
    ("bg", "Bulgarian", "保加利亚语", "български"),
    ("bn", "Bangla", "孟加拉语", "বাংলা"),
    ("ca", "Catalan", "加泰罗尼亚语", "català"),
    ("cs", "Czech", "捷克语", "čeština"),
    ("cy", "Welsh", "威尔士语", "Cymraeg"),
    ("da", "Danish", "丹麦语", "dansk"),
    ("de", "German", "德语", "Deutsch"),
    ("el", "Greek", "希腊语", "Ελληνικά"),
    ("en", "English", "英语", "English"),
    ("eo", "Esperanto", "世界语", "esperanto"),
    ("es", "Spanish", "西班牙语", "español"),
    ("et", "Estonian", "爱沙尼亚语", "eesti"),
    ("eu", "Basque", "巴斯克语", "euskara"),
    ("fa", "Persian", "波斯语", "فارسی"),
    ("fi", "Finnish", "芬兰语", "suomi"),
    ("fr", "French", "法语", "français"),
    ("ga", "Irish", "爱尔兰语", "Gaeilge"),
    ("gl", "Galician", "加利西亚语", "galego"),
    ("he", "Hebrew", "希伯来语", "עברית"),
    ("hi", "Hindi", "印地语", "हिन्दी"),
    ("hr", "Croatian", "克罗地亚语", "hrvatski"),
    ("hu", "Hungarian", "匈牙利语", "magyar"),
    ("hy", "Armenian", "亚美尼亚语", "հայերեն"),
    ("id", "Indonesian", "印度尼西亚语", "Indonesia"),
    ("is", "Icelandic", "冰岛语", "íslenska"),
    ("it", "Italian", "意大利语", "italiano"),
    ("ja", "Japanese", "日语", "日本語"),
    ("ka", "Georgian", "格鲁吉亚语", "ქართული"),
    ("kk", "Kazakh", "哈萨克语", "қазақ тілі"),
    ("ko", "Korean", "韩语", "한국어"),
    ("la", "Latin", "拉丁语", "Latina"),
    ("lb", "Luxembourgish", "卢森堡语", "Lëtzebuergesch"),
    ("lt", "Lithuanian", "立陶宛语", "lietuvių"),
    ("lv", "Latvian", "拉脱维亚语", "latviešu"),
    ("mk", "Macedonian", "马其顿语", "македонски"),
    ("ml", "Malayalam", "马拉雅拉姆语", "മലയാളം"),
    ("ms", "Malay", "马来语", "Melayu"),
    ("mt", "Maltese", "马耳他语", "Malti"),
    ("ne", "Nepali", "尼泊尔语", "नेपाली"),
    ("nl", "Dutch", "荷兰语", "Nederlands"),
    ("no", "Norwegian", "挪威语", "norsk"),
    ("nb", "Norwegian Bokmål", "书面挪威语", "norsk bokmål"),
    ("pl", "Polish", "波兰语", "polski"),
    ("pt", "Portuguese", "葡萄牙语", "português"),
    ("ro", "Romanian", "罗马尼亚语", "română"),
    ("ru", "Russian", "俄语", "русский"),
    ("sk", "Slovak", "斯洛伐克语", "slovenčina"),
    ("sl", "Slovenian", "斯洛文尼亚语", "slovenščina"),
    ("sq", "Albanian", "阿尔巴尼亚语", "shqip"),
    ("sr", "Serbian", "塞尔维亚语", "српски"),
    ("sv", "Swedish", "瑞典语", "svenska"),
    ("sw", "Swahili", "斯瓦希里语", "Kiswahili"),
    ("ta", "Tamil", "泰米尔语", "தமிழ்"),
    ("te", "Telugu", "泰卢固语", "తెలుగు"),
    ("th", "Thai", "泰语", "ไทย"),
    ("tl", "Filipino", "菲律宾语", "Filipino"),
    ("tr", "Turkish", "土耳其语", "Türkçe"),
    ("uk", "Ukrainian", "乌克兰语", "українська"),
    ("ur", "Urdu", "乌尔都语", "اردو"),
    ("vi", "Vietnamese", "越南语", "Tiếng Việt"),
    ("zh", "Chinese", "中文", "中文"),
    ("zh-CN", "Chinese (Simplified)", "简体中文", "简体中文"),
    ("zh-TW", "Chinese (Traditional)", "繁体中文", "繁體中文"),
];

/// Languages offered for "the language you're learning".
pub const LEARN: &[&str] = &[
    "ar", "bg", "ca", "cs", "da", "de", "el", "en", "es", "fa", "fi", "fr", "he", "hi", "hu", "id", "is", "it", "ja", "ka", "kk", "ko", "nl",
    "no", "pl", "pt", "ro", "ru", "sk", "sr", "sv", "sw", "th", "tr", "uk", "vi", "zh",
];

/// Languages to translate into (the web interface's SUPPORTED_LANGUAGES).
pub const TARGETS: &[&str] = &[
    "en", "de", "fr", "it", "pl", "pt", "es", "tr", "uk", "vi", "nl", "sv", "da", "no", "fi", "cs", "ro", "hu", "id", "ru", "zh-CN", "zh-TW", "ja", "ko",
    "ar", "el", "bg",
];

fn find(code: &str) -> Option<&'static (&'static str, &'static str, &'static str, &'static str)> {
    NAMES
        .iter()
        .find(|n| n.0 == code)
        .or_else(|| family(code).and_then(|f| NAMES.iter().find(|n| n.0 == f)))
}

/// "fr" → "French" (or "法语" in the Chinese interface).
pub fn name(code: &str) -> String {
    match find(code) {
        Some(n) if crate::i18n::locale() == "zh-CN" => n.2.to_string(),
        Some(n) => n.1.to_string(),
        None => code.to_string(),
    }
}

/// A short sample in the language itself: its own name.
pub fn sample(code: &str) -> String {
    find(code).map(|n| n.3.to_string()).unwrap_or_else(|| name(code))
}

/// "fr-FR", "FR", "fr_FR" → "fr"; "auto" and the like → None.
pub fn family(code: &str) -> Option<&str> {
    let c = code.trim();
    if c.is_empty() || ["auto", "und", "null", "undefined"].contains(&c.to_ascii_lowercase().as_str()) {
        return None;
    }
    let f = c.split(['-', '_']).next().unwrap_or("");
    ((2..=3).contains(&f.len()) && f.chars().all(|ch| ch.is_ascii_alphabetic())).then_some(f)
}

fn lower_family(code: &str) -> Option<String> {
    family(code).map(|f| f.to_ascii_lowercase())
}

fn in_range(c: char, ranges: &[(u32, u32)]) -> bool {
    let u = c as u32;
    ranges.iter().any(|(a, b)| (*a..=*b).contains(&u))
}

const KANA: &[(u32, u32)] = &[(0x3040, 0x30FF), (0x31F0, 0x31FF), (0xFF66, 0xFF9F)];
const HAN: &[(u32, u32)] = &[(0x3400, 0x4DBF), (0x4E00, 0x9FFF), (0xF900, 0xFAFF), (0x20000, 0x3134F)];

pub fn is_han(c: char) -> bool {
    in_range(c, HAN)
}

/// A best guess from the alphabet alone, for scripts used by one main language.
pub fn from_script(text: &str) -> Option<&'static str> {
    let has = |r: &[(u32, u32)]| text.chars().any(|c| in_range(c, r));
    if has(KANA) {
        return Some("ja");
    }
    for (code, r) in [
        ("ko", &[(0x1100, 0x11FF), (0x3130, 0x318F), (0xAC00, 0xD7AF)][..]),
        ("zh", HAN),
        ("el", &[(0x0370, 0x03FF), (0x1F00, 0x1FFF)]),
        ("he", &[(0x0590, 0x05FF)]),
        ("th", &[(0x0E00, 0x0E7F)]),
        ("ar", &[(0x0600, 0x06FF), (0x0750, 0x077F), (0xFB50, 0xFDFF), (0xFE70, 0xFEFF)]),
        ("hi", &[(0x0900, 0x097F)]),
        ("ka", &[(0x10A0, 0x10FF)]),
        ("hy", &[(0x0530, 0x058F)]),
    ] {
        if has(r) {
            return Some(code);
        }
    }
    None
}

/// The language the user is learning (Settings → Pronunciation).
pub fn learn_lang() -> String {
    crate::bg::state().db.lock().ok().and_then(|c| crate::db::setting(&c, "native_learn_lang")).unwrap_or_default()
}

/// The language to speak `text` in: the hints, then the alphabet, then the language being learned.
pub fn speech_lang(text: &str, hints: &[&str]) -> Option<String> {
    let script = from_script(text);
    for h in hints {
        if let Some(f) = lower_family(h) {
            if script.is_none() || script == Some(f.as_str()) || (script == Some("zh") && f == "ja") {
                return Some(f);
            }
        }
    }
    script.map(String::from).or_else(|| lower_family(&learn_lang()))
}

/// Like speech_lang, but a kanji-only word is Japanese when the sentence has kana
/// or the user is learning Japanese.
pub fn word_lang(text: &str, context: &str, hints: &[&str]) -> Option<String> {
    let t = text.trim();
    if !t.is_empty() && t.chars().all(|c| is_han(c) || c.is_whitespace() || "々〆ヶ".contains(c)) {
        let kana = context.chars().any(|c| in_range(c, KANA));
        if kana || hints.iter().any(|h| lower_family(h).as_deref() == Some("ja")) || lower_family(&learn_lang()).as_deref() == Some("ja") {
            return Some("ja".into());
        }
    }
    speech_lang(text, hints)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn families() {
        assert_eq!(family("fr-FR"), Some("fr"));
        assert_eq!(family("auto"), None);
        assert_eq!(from_script("こんにちは"), Some("ja"));
        assert_eq!(from_script("学生"), Some("zh"));
        assert_eq!(from_script("hello"), None);
    }
}
