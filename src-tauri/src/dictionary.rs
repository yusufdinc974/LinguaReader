// Offline dictionaries, ported from electron/dictionary.ts and electron/dictLookup.ts.
// Definitions, examples and synonyms from Wiktionary (via kaikki.org), one SQLite
// file per language, downloaded on request into <data>/dictionaries. The files are
// built by scripts/build-dictionary.mjs and published as assets of the
// "dictionaries-1" release, with a manifest that pins each file's SHA-256.

use crate::db::{self, word_key};
use regex::Regex;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};
use unicode_normalization::UnicodeNormalization;

const RELEASE: &str = "https://github.com/yusufdinc974/LinguaReader/releases/download/dictionaries-1/";
const SCHEMA: i64 = 1;

#[derive(Serialize, Clone)]
pub struct DictionaryInfo {
    lang: String,
    file: String,
    bytes: u64,
    sha256: String,
    entries: u64,
}

#[derive(Default)]
pub struct Dictionaries {
    open: Mutex<HashMap<String, Connection>>,
    manifest: Mutex<Option<(Instant, Vec<DictionaryInfo>)>>,
    /// Languages being downloaded, so a second click waits for the same download
    jobs: tokio::sync::Mutex<HashSet<String>>,
}

fn valid_lang(l: &str) -> bool {
    (2..=3).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_lowercase())
}

fn dir() -> PathBuf {
    db::data_dir().join("dictionaries")
}

fn file_for(lang: &str) -> PathBuf {
    dir().join(format!("{lang}.db"))
}

fn installed() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".db")).filter(|l| valid_lang(l)).map(String::from))
        .collect();
    out.sort();
    out
}

async fn load_manifest(d: &Dictionaries, http: &reqwest::Client) -> Result<Vec<DictionaryInfo>, String> {
    if let Some((at, list)) = d.manifest.lock().unwrap().as_ref() {
        if at.elapsed() < Duration::from_secs(3600) {
            return Ok(list.clone());
        }
    }
    let res = http.get(format!("{RELEASE}dictionaries.json")).send().await.map_err(|e| format!("Could not load the list of dictionaries ({e})."))?;
    if !res.status().is_success() {
        return Err(if res.status().as_u16() == 404 { "No dictionaries are published yet.".into() } else { format!("Could not load the list of dictionaries ({}).", res.status().as_u16()) });
    }
    let raw: Value = res.json().await.map_err(|e| e.to_string())?;
    let file_ok = |f: &str| f.strip_suffix(".db.gz").map(valid_lang).unwrap_or(false);
    let list: Vec<DictionaryInfo> = raw["dictionaries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| {
            x["lang"].as_str().map(valid_lang).unwrap_or(false)
                && x["file"].as_str().map(file_ok).unwrap_or(false)
                && x["sha256"].as_str().map(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).unwrap_or(false)
        })
        .map(|x| DictionaryInfo {
            lang: x["lang"].as_str().unwrap().into(),
            file: x["file"].as_str().unwrap().into(),
            bytes: x["bytes"].as_u64().unwrap_or(0),
            sha256: x["sha256"].as_str().unwrap().into(),
            entries: x["entries"].as_u64().unwrap_or(0),
        })
        .collect();
    *d.manifest.lock().unwrap() = Some((Instant::now(), list.clone()));
    Ok(list)
}

/// Files built before the forms-by-entry index (for highlighting forms) get it once.
fn ensure_forms_index(file: &PathBuf) {
    if let Ok(c) = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_WRITE) {
        let has = c.query_row("SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'forms_entry'", [], |_| Ok(())).is_ok();
        if !has {
            if let Err(e) = c.execute("CREATE INDEX IF NOT EXISTS forms_entry ON forms (entry)", []) {
                log::warn!("[dictionary] could not add the forms index: {e}");
            }
        }
    }
}

fn with_dict<T>(d: &Dictionaries, lang: &str, f: impl FnOnce(&Connection) -> T) -> Option<T> {
    let mut open = d.open.lock().unwrap();
    if !open.contains_key(lang) {
        let file = file_for(lang);
        if !file.exists() {
            return None;
        }
        ensure_forms_index(&file);
        let c = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        open.insert(lang.to_string(), c);
    }
    open.get(lang).map(f)
}

async fn install(app: &AppHandle, d: &Dictionaries, http: &reqwest::Client, lang: &str) -> Result<(), String> {
    let info = load_manifest(d, http).await?.into_iter().find(|x| x.lang == lang).ok_or("There is no dictionary for this language yet.")?;
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let mut res = http.get(format!("{RELEASE}{}", info.file)).timeout(Duration::from_secs(1800)).send().await.map_err(|e| format!("Download failed ({e})"))?;
    if !res.status().is_success() {
        return Err(format!("Download failed ({})", res.status().as_u16()));
    }
    let total = res.content_length().unwrap_or(info.bytes);
    let gz = file_for(lang).with_extension("db.gz.part");
    let part = file_for(lang).with_extension("db.part");
    let result = async {
        // Download to disk (not memory), hashing on the way
        let mut out = std::fs::File::create(&gz).map_err(|e| e.to_string())?;
        let mut hash = Sha256::new();
        let (mut got, mut last) = (0u64, 0u64);
        while let Some(chunk) = res.chunk().await.map_err(|e| format!("Download failed ({e})"))? {
            hash.update(&chunk);
            out.write_all(&chunk).map_err(|e| e.to_string())?;
            got += chunk.len() as u64;
            if got - last > 256 * 1024 || got == total {
                last = got;
                let _ = app.emit("dict-progress", serde_json::json!({ "lang": lang, "got": got, "total": total }));
            }
        }
        drop(out);
        if format!("{:x}", hash.finalize()) != info.sha256 {
            return Err("The dictionary download was damaged. Please try again.".to_string());
        }
        let (gz2, part2) = (gz.clone(), part.clone());
        tauri::async_runtime::spawn_blocking(move || -> std::io::Result<()> {
            let mut dec = flate2::read::GzDecoder::new(std::io::BufReader::new(std::fs::File::open(gz2)?));
            let mut f = std::fs::File::create(part2)?;
            std::io::copy(&mut dec, &mut f)?;
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
        // Check it before it replaces anything
        {
            let test = Connection::open_with_flags(&part, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| e.to_string())?;
            let schema: Option<String> = test.query_row("SELECT v FROM meta WHERE k = 'schema'", [], |r| r.get(0)).ok();
            if schema.and_then(|s| s.parse::<i64>().ok()) != Some(SCHEMA) {
                return Err("This dictionary needs a newer version of LinguaReader.".to_string());
            }
        }
        d.open.lock().unwrap().remove(lang);
        std::fs::rename(&part, file_for(lang)).map_err(|e| e.to_string())
    }
    .await;
    let _ = std::fs::remove_file(&gz);
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

// ---------------------------------------------------------------- lookup

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DictEntry {
    word: String,
    pos: String,
    #[serde(skip_serializing_if = "Value::is_null")]
    ipa: Value,
    senses: Value,
    #[serde(skip_serializing_if = "Value::is_null")]
    synonyms: Value,
    #[serde(skip_serializing_if = "Value::is_null")]
    antonyms: Value,
    #[serde(skip_serializing_if = "Value::is_null")]
    form_of: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    via_form: Option<String>,
}

fn to_entry(word: String, data: &str, via: Option<String>) -> Option<DictEntry> {
    let d: Value = serde_json::from_str(data).ok()?;
    Some(DictEntry {
        word,
        pos: d["p"].as_str().unwrap_or("").into(),
        ipa: d["i"].clone(),
        senses: if d["s"].is_array() { d["s"].clone() } else { Value::Array(vec![]) },
        synonyms: d["y"].clone(),
        antonyms: d["a"].clone(),
        form_of: d["f"].clone(),
        via_form: via,
    })
}

type Row = (i64, String, String);

fn by_key(h: &Connection, k: &str) -> rusqlite::Result<Vec<Row>> {
    let mut s = h.prepare_cached("SELECT id, word, data FROM entries WHERE key = ? ORDER BY id LIMIT 8")?;
    let r = s.query_map([k], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect();
    r
}

/// Entries for `text`: the word itself, the headword of an inflected form, and what a form-of entry points to.
pub fn lookup(h: &Connection, text: &str, limit: usize) -> rusqlite::Result<Vec<DictEntry>> {
    let k = word_key(text);
    if k.is_empty() || k.encode_utf16().count() > 100 {
        return Ok(vec![]);
    }
    let mut seen = HashSet::new();
    let mut out: Vec<DictEntry> = vec![];
    let mut add = |out: &mut Vec<DictEntry>, (id, word, data): Row, via: Option<String>| {
        if out.len() >= limit || !seen.insert(id) {
            return;
        }
        if let Some(e) = to_entry(word, &data, via) {
            out.push(e);
        }
    };
    // Exact case first ("Pomme" the name after "pomme" the fruit only if typed so)
    let mut exact = by_key(h, &k)?;
    let typed = text.trim();
    exact.sort_by_key(|r| r.1 != typed);
    for r in exact {
        add(&mut out, r, None);
    }
    let forms: Vec<(Row, Option<String>)> = {
        let mut s = h.prepare_cached("SELECT e.id, e.word, e.data, f.tags FROM forms f JOIN entries e ON e.id = f.entry WHERE f.key = ? ORDER BY e.id LIMIT 8")?;
        let r = s.query_map([&k], |r| Ok(((r.get(0)?, r.get(1)?, r.get(2)?), r.get::<_, Option<String>>(3)?)))?.collect::<Result<_, _>>()?;
        r
    };
    for (r, tags) in forms {
        add(&mut out, r, Some(tags.filter(|t| !t.is_empty()).unwrap_or_else(|| "form".into())));
    }
    // "mangé: past participle of manger" → also show "manger"
    let lemmas: Vec<String> = out.iter().flat_map(|e| e.form_of.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from))).collect();
    for lemma in lemmas {
        for r in by_key(h, &word_key(&lemma))? {
            add(&mut out, r, None);
        }
    }
    Ok(out)
}

static LATIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Latin}").unwrap());
static IPA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\x{0250}-\x{02af}\x{02b0}-\x{02ff}]").unwrap());
static NOT_A_FORM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(auxiliary|diminutive|augmentative|noun-from-verb|romanization|historical|obsolete|archaic|dated|abbreviation)\b|^(perfective|imperfective)$").unwrap()
});
static CYRILLIC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Cyrillic}").unwrap());
static ARABIC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Arabic}").unwrap());
static HAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Han}").unwrap());
static KANA_ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{Hiragana}\p{Katakana}ー]+$").unwrap());

/// Marks dictionaries add but books don't print: stress in Cyrillic languages,
/// stress inside Italian words (a final accent as in "città" is real spelling),
/// and Arabic vowel signs.
pub fn as_printed(s: &str, lang: Option<&str>) -> String {
    if CYRILLIC.is_match(s) {
        return s.nfd().filter(|c| *c != '\u{300}' && *c != '\u{301}').nfc().collect();
    }
    if ARABIC.is_match(s) {
        return s.chars().filter(|c| !matches!(*c, '\u{64b}'..='\u{65f}' | '\u{670}' | '\u{640}')).collect();
    }
    if lang == Some("it") {
        let chars: Vec<char> = s.chars().collect();
        return chars
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let next_letter = chars.get(i + 1).map(|n| n.is_alphabetic()).unwrap_or(false);
                if next_letter && "àèéìíòóùú".contains(*c) { c.nfd().next().unwrap_or(*c) } else { *c }
            })
            .collect();
    }
    s.to_string()
}

/// Other spellings of `text` to highlight in the reader (see formsOf in electron/dictLookup.ts).
pub fn forms_of(h: &Connection, text: &str, lang: Option<&str>, limit: usize) -> rusqlite::Result<Vec<String>> {
    let k = word_key(text);
    if k.is_empty() || k.encode_utf16().count() > 100 {
        return Ok(vec![]);
    }
    let ids_by_key = |key: &str| -> rusqlite::Result<Vec<(i64, String)>> {
        let mut s = h.prepare_cached("SELECT id, data FROM entries WHERE key = ? ORDER BY id LIMIT 6")?;
        let r = s.query_map([key], |r| Ok((r.get(0)?, r.get(1)?)))?.collect();
        r
    };
    let mut ids: Vec<i64> = vec![];
    let push = |ids: &mut Vec<i64>, id: i64| {
        if !ids.contains(&id) {
            ids.push(id);
        }
    };
    let own = ids_by_key(&k)?;
    // A headword in its own right ("Haus") isn't also a form of something else ("hausen")
    let is_form = own.is_empty() || own.iter().all(|r| r.1.contains("\"f\":["));
    let mut rows = own;
    if is_form {
        let mut s = h.prepare_cached("SELECT e.id, e.data FROM forms f JOIN entries e ON e.id = f.entry WHERE f.key = ? AND (f.tags IS NULL OR f.tags NOT LIKE '%auxiliary%') ORDER BY e.id LIMIT 4")?;
        rows.extend(s.query_map([&k], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?);
    }
    for (id, data) in &rows {
        push(&mut ids, *id);
        // A form-of entry ("mangé") brings its headword's forms along
        if !is_form {
            continue;
        }
        if let Ok(d) = serde_json::from_str::<Value>(data) {
            for lemma in d["f"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                for (x, _) in ids_by_key(&word_key(lemma))? {
                    push(&mut ids, x);
                }
            }
        }
    }
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let marks = |n: usize| vec!["?"; n].join(",");
    // An alternative spelling with its own table (μιλώ → μιλάω, 学校 → 學校) brings those forms too
    let first: Vec<i64> = ids.iter().take(6).copied().collect();
    let alts: Vec<String> = {
        let mut s = h.prepare(&format!("SELECT key FROM forms WHERE entry IN ({}) AND tags LIKE '%alternative%' LIMIT 6", marks(first.len())))?;
        let r = s.query_map(rusqlite::params_from_iter(&first), |r| r.get(0))?.collect::<Result<_, _>>()?;
        r
    };
    for a in alts {
        for (x, _) in ids_by_key(&a)? {
            push(&mut ids, x);
        }
    }
    let list: Vec<i64> = ids.into_iter().take(10).collect();
    let mut keys: Vec<String> = {
        let mut s = h.prepare(&format!("SELECT key FROM entries WHERE id IN ({})", marks(list.len())))?;
        let r = s.query_map(rusqlite::params_from_iter(&list), |r| r.get(0))?.collect::<Result<_, _>>()?;
        r
    };
    {
        let mut s = h.prepare(&format!("SELECT key, tags FROM forms WHERE entry IN ({}) LIMIT 600", marks(list.len())))?;
        for r in s.query_map(rusqlite::params_from_iter(&list), |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))? {
            let (key, tags) = r?;
            if !NOT_A_FORM.is_match(tags.as_deref().unwrap_or("")) {
                keys.push(key);
            }
        }
    }
    let multi = k.contains(' ');
    let latin = LATIN.is_match(&k);
    // Short kana next to a kanji word would light up everywhere
    let kanji = HAN.is_match(&k);
    let mut out: Vec<String> = vec![];
    for f in keys.iter().map(|x| as_printed(x, lang)) {
        let n = f.chars().count();
        if f == k
            || (!multi && f.contains(' '))
            || n < 2
            || (!latin && LATIN.is_match(&f))
            || f.chars().any(|c| c.is_ascii_digit())
            || IPA.is_match(&f)
            || (kanji && n < 3 && KANA_ONLY.is_match(&f))
            || out.contains(&f)
        {
            continue;
        }
        out.push(f);
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- commands

use crate::AppState;

#[tauri::command]
pub fn dict_status() -> Vec<String> {
    installed()
}

#[tauri::command]
pub async fn dict_available(state: State<'_, AppState>) -> Result<Vec<DictionaryInfo>, String> {
    load_manifest(&state.dicts, &state.http).await
}

#[tauri::command]
pub async fn dict_install(app: AppHandle, state: State<'_, AppState>, lang: String) -> Result<Vec<String>, String> {
    if !valid_lang(&lang) {
        return Err("Invalid language".into());
    }
    // One download per language; a second click waits for it
    loop {
        let mut jobs = state.dicts.jobs.lock().await;
        if !jobs.contains(&lang) {
            jobs.insert(lang.clone());
            break;
        }
        drop(jobs);
        tokio::time::sleep(Duration::from_millis(300)).await;
        if file_for(&lang).exists() && !state.dicts.jobs.lock().await.contains(&lang) {
            return Ok(installed());
        }
    }
    let r = install(&app, &state.dicts, &state.http, &lang).await;
    state.dicts.jobs.lock().await.remove(&lang);
    r.map(|_| installed())
}

#[tauri::command]
pub fn dict_remove(state: State<'_, AppState>, lang: String) -> Vec<String> {
    if valid_lang(&lang) {
        state.dicts.open.lock().unwrap().remove(&lang);
        let _ = std::fs::remove_file(file_for(&lang));
    }
    installed()
}

#[tauri::command]
pub fn dict_lookup(state: State<'_, AppState>, lang: String, text: String) -> Option<Vec<DictEntry>> {
    if !valid_lang(&lang) {
        return None;
    }
    with_dict(&state.dicts, &lang, |h| {
        lookup(h, &text, 6).unwrap_or_else(|e| {
            log::error!("[dictionary] lookup failed: {e}");
            vec![]
        })
    })
}

/// Other forms of the user's saved words, for highlighting: [form, saved word] pairs.
#[tauri::command]
pub fn dict_forms(state: State<'_, AppState>, words: Vec<Value>) -> Vec<(String, String)> {
    let mut out = vec![];
    for w in words.iter().take(20000) {
        let (Some(key), Some(lang)) = (w["key"].as_str(), w["lang"].as_str()) else { continue };
        if !valid_lang(lang) {
            continue;
        }
        if let Some(Ok(forms)) = with_dict(&state.dicts, lang, |h| forms_of(h, key, Some(lang), 150)) {
            out.extend(forms.into_iter().map(|f| (f, key.to_string())));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            r#"CREATE TABLE entries (id INTEGER PRIMARY KEY, key TEXT, word TEXT, data TEXT);
            CREATE TABLE forms (key TEXT, entry INTEGER, tags TEXT);
            INSERT INTO entries VALUES (1, 'manger', 'manger', '{"p":"verb","s":[{"g":"to eat"}]}');
            INSERT INTO entries VALUES (2, 'mangé', 'mangé', '{"p":"verb","s":[{"g":"past participle of manger"}],"f":["manger"]}');
            INSERT INTO forms VALUES ('mangeons', 1, 'first-person plural'), ('mangé', 1, 'past participle'), ('avoir', 1, 'auxiliary');"#,
        )
        .unwrap();
        c
    }

    #[test]
    fn looks_up() {
        let c = sample();
        let e = lookup(&c, "Mangé", 6).unwrap();
        assert_eq!(e.iter().map(|e| e.word.as_str()).collect::<Vec<_>>(), vec!["mangé", "manger"]);
        let e = lookup(&c, "mangeons", 6).unwrap();
        assert_eq!(e[0].via_form.as_deref(), Some("first-person plural"));
        let mut f = forms_of(&c, "manger", Some("fr"), 150).unwrap();
        f.sort();
        assert_eq!(f, vec!["mangeons", "mangé"]);
    }

    #[test]
    fn printed() {
        assert_eq!(as_printed("молоко́", None), "молоко");
        assert_eq!(as_printed("mangiàto", Some("it")), "mangiato");
        assert_eq!(as_printed("città", Some("it")), "città");
    }
}

#[cfg(test)]
mod parity {
    use super::*;

    /// Compares with the JS version on real dictionary files:
    /// DICT_PARITY=<json from electron/dictLookup.ts> DICT_DIR=<folder with fr.db, ja.db> cargo test parity -- --ignored
    #[test]
    #[ignore]
    fn matches_js() {
        let expected: Value = serde_json::from_str(&std::fs::read_to_string(std::env::var("DICT_PARITY").unwrap()).unwrap()).unwrap();
        let dir = PathBuf::from(std::env::var("DICT_DIR").unwrap());
        let mut bad = 0;
        for (k, want) in expected.as_object().unwrap() {
            let (lang, key) = k.split_once('|').unwrap();
            let h = Connection::open(dir.join(format!("{lang}.db"))).unwrap();
            let got_l = serde_json::to_value(lookup(&h, key, 6).unwrap()).unwrap();
            let got_f = serde_json::to_value(forms_of(&h, key, Some(lang), 150).unwrap()).unwrap();
            if got_l != want["lookup"] || got_f != want["forms"] {
                bad += 1;
                if bad < 5 {
                    eprintln!("{k}\n  js   {}\n  rust {}\n  js   {}\n  rust {}", want["lookup"], got_l, want["forms"], got_f);
                }
            }
        }
        assert_eq!(bad, 0, "{bad} of {} words differ", expected.as_object().unwrap().len());
    }
}
