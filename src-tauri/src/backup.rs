// Backups, list files and CSV, ported from electron/backup.ts, electron/main.ts
// (export-data, import-data, parse-import-file, import-words-to-list, export-list)
// and wordsCsv in electron/anki.ts. Backups and phone uploads come from
// outside the app, so every field is checked before it is written.

use crate::{db, secrets};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;

const MAX_ROWS: usize = 200_000;
const MAX_TEXT: usize = 10_000;

pub struct List { id: i64, name: String, description: Option<String>, color: Option<String>, created_at: Option<String> }
pub struct Word {
    id: i64, word: String, translation: String, source_language: String, target_language: String,
    sentence_context: Option<String>, pdf_name: Option<String>, created_at: Option<String>, mastery_level: i64,
}
pub struct Fam {
    word_lower: String, familiarity_level: i64, translation: Option<String>, easiness_factor: f64,
    interval: i64, repetitions: i64, next_review_date: Option<String>, last_review_date: Option<String>,
}
pub struct Backup {
    lists: Vec<List>,
    words: Vec<Word>,
    items: Vec<(i64, i64)>,
    fam: Vec<Fam>,
    settings: Vec<(String, String)>,
}

/// A whole JSON number (JS `Number.isInteger`), else `d`.
fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9e15).map(|f| f as i64)),
        _ => None,
    }
}
fn num(v: &Value, d: f64) -> f64 {
    v.as_f64().filter(|f| f.is_finite()).unwrap_or(d)
}
fn text(v: &Value, max: usize) -> Option<String> {
    v.as_str().filter(|s| s.encode_utf16().count() <= max).map(String::from)
}
/// Lists exported by the phone app carry the color as a number or "0xFFRRGGBB".
fn color(v: &Value) -> Option<String> {
    let s = match v {
        Value::Number(_) => format!("0x{:08x}", int(v)? as u32),
        Value::String(s) => s.clone(),
        _ => return None,
    };
    let hex = |t: &str| t.chars().all(|c| c.is_ascii_hexdigit());
    if s.len() == 10 && s.starts_with("0x") && hex(&s[2..]) {
        return Some(format!("#{}", &s[4..]));
    }
    (s.starts_with('#') && (4..=9).contains(&s.len()) && hex(&s[1..])).then_some(s)
}
fn date(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    let b = s.as_bytes();
    let ok = s.len() <= 40 && b.len() >= 10 && b[..4].iter().all(u8::is_ascii_digit) && b[4] == b'-' && b[5..7].iter().all(u8::is_ascii_digit) && b[7] == b'-' && b[8..10].iter().all(u8::is_ascii_digit);
    ok.then(|| s.to_string())
}
fn rows<'a>(v: &'a Value, field: &str) -> Result<&'a [Value], String> {
    match v {
        Value::Null => Ok(&[]),
        Value::Array(a) if a.len() > MAX_ROWS => Err(format!("{field} has too many entries")),
        Value::Array(a) => Ok(a),
        _ => Err(format!("{field} is not a list")),
    }
}

/// Returns a cleaned copy of a backup, or a short reason it can't be used.
pub fn parse(data: &Value) -> Result<Backup, String> {
    let truthy = |v: &Value| !matches!(v, Value::Null | Value::Bool(false)) && v.as_f64() != Some(0.0) && v.as_str() != Some("");
    if !data.is_object() || !truthy(&data["version"]) || !data["wordLists"].is_array() || !data["words"].is_array() {
        return Err("Invalid backup file format".into());
    }
    let mut b = Backup { lists: vec![], words: vec![], items: vec![], fam: vec![], settings: vec![] };
    for r in rows(&data["wordLists"], "wordLists")?.iter().filter(|r| r.is_object()) {
        let (Some(id), Some(name)) = (int(&r["id"]), text(&r["name"], 500).filter(|n| !n.is_empty())) else { continue };
        b.lists.push(List { id, name, description: text(&r["description"], MAX_TEXT), color: color(&r["color"]), created_at: date(&r["created_at"]) });
    }
    for r in rows(&data["words"], "words")?.iter().filter(|r| r.is_object()) {
        let (Some(id), Some(word), Some(translation)) = (int(&r["id"]), text(&r["word"], 1000).filter(|w| !w.is_empty()), text(&r["translation"], MAX_TEXT)) else { continue };
        b.words.push(Word {
            id, word, translation,
            source_language: text(&r["source_language"], 20).unwrap_or_default(),
            target_language: text(&r["target_language"], 20).unwrap_or_default(),
            sentence_context: text(&r["sentence_context"], MAX_TEXT),
            pdf_name: text(&r["pdf_name"], 1000),
            created_at: date(&r["created_at"]),
            mastery_level: int(&r["mastery_level"]).unwrap_or(0),
        });
    }
    for r in rows(&data["wordListItems"], "wordListItems")?.iter().filter(|r| r.is_object()) {
        if let (Some(l), Some(w)) = (int(&r["word_list_id"]), int(&r["word_id"])) {
            b.items.push((l, w));
        }
    }
    for r in rows(&data["wordFamiliarity"], "wordFamiliarity")?.iter().filter(|r| r.is_object()) {
        let Some(word_lower) = text(&r["word_lower"], 1000).filter(|w| !w.is_empty()) else { continue };
        b.fam.push(Fam {
            word_lower,
            familiarity_level: int(&r["familiarity_level"]).unwrap_or(1).clamp(0, 5),
            translation: text(&r["translation"], MAX_TEXT),
            easiness_factor: num(&r["easiness_factor"], 2.5).clamp(1.3, 5.0),
            interval: int(&r["interval"]).unwrap_or(0).clamp(0, 36500),
            repetitions: int(&r["repetitions"]).unwrap_or(0).clamp(0, 100_000),
            next_review_date: date(&r["next_review_date"]),
            last_review_date: date(&r["last_review_date"]),
        });
    }
    for r in rows(&data["userSettings"], "userSettings")?.iter().filter(|r| r.is_object()) {
        if let (Some(k), Some(v)) = (text(&r["key"], 100).filter(|k| !k.is_empty()), text(&r["value"], 1000)) {
            b.settings.push((k, v));
        }
    }
    Ok(b)
}

/// Merges a backup or phone upload into the database (same rules as runImportTransaction).
pub fn import(c: &Connection, raw: &Value) -> Value {
    let data = match parse(raw) {
        Ok(d) => d,
        Err(e) => return json!({ "success": false, "error": e }),
    };
    match import_parsed(c, &data) {
        Ok((l, w, f)) => json!({ "success": true, "imported": { "lists": l, "words": w, "familiarity": f } }),
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
}

fn import_parsed(c: &Connection, data: &Backup) -> rusqlite::Result<(i64, i64, i64)> {
    let tx = c.unchecked_transaction()?;
    let (mut nl, mut nw, mut nf) = (0, 0, 0);
    let mut list_ids: HashMap<i64, i64> = HashMap::new();
    for l in &data.lists {
        let existing: Option<i64> = c.query_row("SELECT id FROM word_lists WHERE name = ?", [&l.name], |r| r.get(0)).optional()?;
        match existing {
            Some(id) => {
                list_ids.insert(l.id, id);
                if let Some(col) = &l.color {
                    c.execute("UPDATE word_lists SET color = ? WHERE id = ?", params![col, id])?;
                }
            }
            None => {
                c.execute(
                    "INSERT INTO word_lists (name, description, color, created_at) VALUES (?, ?, ?, COALESCE(?, CURRENT_TIMESTAMP))",
                    params![l.name, l.description, l.color, l.created_at],
                )?;
                list_ids.insert(l.id, c.last_insert_rowid());
                nl += 1;
            }
        }
    }
    let mut word_ids: HashMap<i64, i64> = HashMap::new();
    for w in &data.words {
        let existing: Option<i64> = c.query_row("SELECT id FROM words WHERE word = ? AND translation = ?", [&w.word, &w.translation], |r| r.get(0)).optional()?;
        match existing {
            Some(id) => {
                word_ids.insert(w.id, id);
            }
            None => {
                c.execute(
                    "INSERT INTO words (word, translation, source_language, target_language, sentence_context, pdf_name, created_at, mastery_level) VALUES (?, ?, ?, ?, ?, ?, COALESCE(?, CURRENT_TIMESTAMP), ?)",
                    params![w.word, w.translation, w.source_language, w.target_language, w.sentence_context, w.pdf_name, w.created_at, w.mastery_level],
                )?;
                word_ids.insert(w.id, c.last_insert_rowid());
                nw += 1;
            }
        }
    }
    for (l, w) in &data.items {
        if let (Some(l), Some(w)) = (list_ids.get(l), word_ids.get(w)) {
            c.execute("INSERT OR IGNORE INTO word_list_items (word_list_id, word_id) VALUES (?, ?)", [l, w])?;
        }
    }
    for f in &data.fam {
        let key = db::word_key(&f.word_lower);
        let exists = c.query_row("SELECT 1 FROM word_familiarity WHERE word_lower = ?", [&key], |_| Ok(())).optional()?.is_some();
        if !exists {
            c.execute(
                "INSERT INTO word_familiarity (word_lower, familiarity_level, translation, easiness_factor, interval, repetitions, next_review_date, last_review_date, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)",
                params![key, f.familiarity_level, f.translation, f.easiness_factor, f.interval, f.repetitions, f.next_review_date, f.last_review_date],
            )?;
            nf += 1;
        }
    }
    for (k, v) in &data.settings {
        // Never secrets or internal state (a backup or phone could carry anything here)
        if secrets::PORTABLE_SETTINGS.contains(&k.as_str()) {
            c.execute("INSERT OR IGNORE INTO user_settings (key, value) VALUES (?, ?)", [k, v])?;
        }
    }
    tx.commit()?;
    Ok((nl, nw, nf))
}

/// Everything a backup file or phone sync carries.
pub fn export_all(c: &Connection) -> rusqlite::Result<Value> {
    let settings: Vec<Value> = db::all(c, "SELECT key, value FROM user_settings", [])?
        .into_iter()
        .filter(|r| r["key"].as_str().map(|k| secrets::PORTABLE_SETTINGS.contains(&k)).unwrap_or(false))
        .collect();
    Ok(json!({
        "version": 1,
        "exportedAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "wordLists": db::all(c, "SELECT * FROM word_lists", [])?,
        "words": db::all(c, "SELECT * FROM words", [])?,
        "wordListItems": db::all(c, "SELECT * FROM word_list_items", [])?,
        "quizResults": db::all(c, "SELECT * FROM quiz_results", [])?,
        "userSettings": settings,
        "wordFamiliarity": db::all(c, "SELECT * FROM word_familiarity", [])?,
    }))
}

/// Words from a list file (words-only format) into a list.
pub fn import_words_to_list(c: &Connection, list_id: i64, words: &[Value]) -> Value {
    let run = || -> rusqlite::Result<(i64, i64)> {
        let tx = c.unchecked_transaction()?;
        let (mut nw, mut nf) = (0, 0);
        for w in words {
            let (Some(word), Some(tr)) = (w["word"].as_str(), w["translation"].as_str()) else { continue };
            let existing: Option<i64> = c.query_row("SELECT id FROM words WHERE word = ? AND translation = ?", [word, tr], |r| r.get(0)).optional()?;
            let id = match existing {
                Some(id) => id,
                None => {
                    c.execute(
                        "INSERT INTO words (word, translation, source_language, target_language, sentence_context, pdf_name, created_at, mastery_level) VALUES (?, ?, ?, ?, '', 'imported', CURRENT_TIMESTAMP, 0)",
                        params![word, tr, w["source_language"].as_str().filter(|s| !s.is_empty()).unwrap_or("auto"), w["target_language"].as_str().filter(|s| !s.is_empty()).unwrap_or("en")],
                    )?;
                    nw += 1;
                    c.last_insert_rowid()
                }
            };
            c.execute("INSERT OR IGNORE INTO word_list_items (word_list_id, word_id) VALUES (?, ?)", [list_id, id])?;
            let key = db::word_key(word);
            if c.query_row("SELECT 1 FROM word_familiarity WHERE word_lower = ?", [&key], |_| Ok(())).optional()?.is_none() {
                c.execute(
                    "INSERT INTO word_familiarity (word_lower, familiarity_level, translation, easiness_factor, interval, repetitions, next_review_date, updated_at) VALUES (?, 1, ?, 2.5, 0, 0, ?, CURRENT_TIMESTAMP)",
                    params![key, tr, db::today()],
                )?;
                nf += 1;
            }
        }
        tx.commit()?;
        Ok((nw, nf))
    };
    match run() {
        Ok((w, f)) => json!({ "success": true, "imported": { "words": w, "familiarity": f } }),
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
}

/// One list as a JSON file: with review progress (a personal backup) or words only (to share).
pub fn export_list(c: &Connection, list_id: i64, include_progress: bool) -> rusqlite::Result<Option<(String, Value, usize)>> {
    let list = db::one(c, "SELECT * FROM word_lists WHERE id = ?", [list_id])?;
    if list.is_null() {
        return Ok(None);
    }
    let name = list["name"].as_str().unwrap_or("").to_string();
    let words = db::all(
        c,
        "SELECT w.word, w.translation, w.source_language, w.target_language FROM words w JOIN word_list_items wli ON w.id = wli.word_id WHERE wli.word_list_id = ?",
        [list_id],
    )?;
    let n = words.len();
    let data = if include_progress {
        let mut out = Vec::with_capacity(n);
        for w in &words {
            let f = db::one(c, "SELECT * FROM word_familiarity WHERE word_lower = ?", [db::word_key(w["word"].as_str().unwrap_or(""))])?;
            // `x || default`, as the Electron app wrote it
            let or = |v: &Value, d: Value| if v.is_null() || v.as_f64() == Some(0.0) || v.as_str() == Some("") { d } else { v.clone() };
            out.push(json!({
                "word": w["word"], "translation": w["translation"],
                "source_language": w["source_language"], "target_language": w["target_language"],
                "familiarity_level": or(&f["familiarity_level"], json!(1)),
                "easiness_factor": or(&f["easiness_factor"], json!(2.5)),
                "interval": or(&f["interval"], json!(0)),
                "repetitions": or(&f["repetitions"], json!(0)),
                "next_review_date": or(&f["next_review_date"], Value::Null),
            }));
        }
        json!({ "listName": name, "listDescription": list["description"], "exportedAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true), "words": out })
    } else {
        json!({ "listName": name, "words": words.iter().map(|w| json!({ "word": w["word"], "translation": w["translation"] })).collect::<Vec<_>>() })
    };
    let base: String = name.chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' }).collect();
    let file = if include_progress { format!("{base}-with-progress.json") } else { format!("{base}.json") };
    Ok(Some((file, data, n)))
}

/// What a chosen JSON file is: a full backup or a word list.
pub fn classify_import(data: Value) -> Value {
    let truthy = |v: &Value| !matches!(v, Value::Null | Value::Bool(false)) && v.as_f64() != Some(0.0) && v.as_str() != Some("");
    if truthy(&data["version"]) && truthy(&data["wordLists"]) && truthy(&data["words"]) {
        return json!({ "success": true, "type": "full-backup", "data": data });
    }
    if data["words"].is_array() {
        let name = if truthy(&data["listName"]) { data["listName"].clone() } else { Value::Null };
        let desc = if truthy(&data["listDescription"]) { data["listDescription"].clone() } else { json!("") };
        return json!({ "success": true, "type": "words-only", "listName": name, "listDescription": desc, "words": data["words"] });
    }
    json!({ "success": false, "error": "Unknown file format" })
}

/// A list's words with their progress, for the Anki and CSV exports.
pub fn export_rows(c: &Connection, list_id: i64) -> rusqlite::Result<Vec<Value>> {
    db::all(
        c,
        "SELECT w.word, w.translation, w.sentence_context, w.source_language, w.target_language, w.pdf_name, w.created_at,
                wf.familiarity_level, wf.easiness_factor, wf.interval, wf.repetitions, wf.next_review_date
         FROM words w
         JOIN word_list_items wli ON w.id = wli.word_id
         LEFT JOIN word_familiarity wf ON wf.word_lower = word_key(w.word)
         WHERE wli.word_list_id = ?
         ORDER BY wli.added_at",
        [list_id],
    )
}

fn csv_cell(v: &Value) -> String {
    let s = match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    // A leading = + @ (or -digit) is prefixed so spreadsheets don't run it as a formula
    let b = s.as_bytes();
    let formula = matches!(b.first(), Some(b'=' | b'+' | b'@' | b'\t' | b'\r')) || (b.first() == Some(&b'-') && matches!(b.get(1), Some(b'0'..=b'9' | b'.' | b'(')));
    let safe = if formula { format!("'{s}") } else { s.clone() };
    if safe.contains(['"', ',', '\r', '\n']) || safe != s { format!("\"{}\"", safe.replace('"', "\"\"")) } else { safe }
}

/// A CSV file (UTF-8 with a byte order mark, so Excel reads accents right).
pub fn words_csv(rows: &[Value]) -> String {
    let level = |v: &Value| match v.as_i64().unwrap_or(1) {
        1 => "New", 2 => "Seen", 3 => "Learning", 4 => "Familiar", 5 => "Known", _ => "",
    };
    let mut out = String::from("\u{feff}Word,Translation,Sentence,Language,Translation language,Source,Level,Next review,Added\r\n");
    for w in rows {
        let lang = w["source_language"].as_str().filter(|l| !l.is_empty() && *l != "auto").unwrap_or("");
        let cells = [
            w["word"].clone(), w["translation"].clone(), w["sentence_context"].clone(), json!(lang), w["target_language"].clone(),
            w["pdf_name"].clone(), json!(level(&w["familiarity_level"])), w["next_review_date"].clone(), w["created_at"].clone(),
        ];
        out.push_str(&cells.iter().map(csv_cell).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
}

/// Characters Windows, macOS and Linux all accept in a file name.
pub fn safe_file_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if "\\/:*?\"<>|".contains(c) || (c as u32) < 0x20 { '_' } else { c }).collect();
    let mut collapsed = String::new();
    for c in s.chars() {
        if !(c == '_' && collapsed.ends_with('_')) {
            collapsed.push(c);
        }
    }
    let t = collapsed.trim().to_string();
    if t.is_empty() { "words".into() } else { t }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn round_trip() {
        let a = db::open(Path::new(":memory:")).unwrap();
        a.execute("INSERT INTO word_lists (name, color) VALUES ('L', '#fff')", []).unwrap();
        a.execute("INSERT INTO words (word, translation, source_language, target_language) VALUES ('Kedi', 'cat', 'tr', 'en')", []).unwrap();
        a.execute("INSERT INTO word_list_items (word_list_id, word_id) VALUES (1, 1)", []).unwrap();
        a.execute("INSERT INTO word_familiarity (word_lower, familiarity_level, repetitions) VALUES ('kedi', 3, 2)", []).unwrap();
        a.execute("INSERT INTO user_settings (key, value) VALUES ('deepl_api_key', 'secret')", []).unwrap();
        let data = export_all(&a).unwrap();
        assert!(!data.to_string().contains("secret"));

        let b = db::open(Path::new(":memory:")).unwrap();
        let r = import(&b, &data);
        assert_eq!(r["imported"], json!({ "lists": 1, "words": 1, "familiarity": 1 }));
        assert_eq!(db::one(&b, "SELECT repetitions FROM word_familiarity WHERE word_lower = 'kedi'", []).unwrap()["repetitions"], 2);
        // Again: nothing new
        assert_eq!(import(&b, &data)["imported"], json!({ "lists": 0, "words": 0, "familiarity": 0 }));
    }

    #[test]
    fn cleans_input() {
        assert_eq!(color(&json!("0xFF112233")), Some("#112233".into()));
        assert_eq!(color(&json!(0xFF112233u32)), Some("#112233".into()));
        assert_eq!(color(&json!("red")), None);
        assert!(parse(&json!({ "version": 1, "wordLists": "x", "words": [] })).is_err());
        assert_eq!(csv_cell(&json!("=SUM(A1)")), "\"'=SUM(A1)\"");
        assert_eq!(csv_cell(&json!("a,b")), "\"a,b\"");
        assert_eq!(safe_file_name("a/b:c"), "a_b_c");
    }
}
