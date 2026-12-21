// The SQLite database: the same file and schema as the Electron app, so an
// existing library, word lists and review progress carry over unchanged.

use rusqlite::{functions::FunctionFlags, params, types::ValueRef, Connection, Params, Row};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

/// Preset list colors, as in the Electron app.
pub const LIST_COLORS: [&str; 15] = [
    "#ef4444", "#f97316", "#eab308", "#22c55e", "#10b981", "#14b8a6", "#06b6d4", "#0ea5e9", "#3b82f6",
    "#6366f1", "#8b5cf6", "#a855f7", "#d946ef", "#ec4899", "#f43f5e",
];

/// Where the Electron app keeps its data (`app.getPath('userData')` with the app named
/// "LinguaReader"). Tauri uses the same folder so nothing has to be moved.
pub fn data_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("LinguaReader")
}

/// The one key used to link a saved word to its review progress
/// (word_familiarity.word_lower). Unicode-aware lowercase, NFC, single spaces.
/// Keep identical to `wordKey` in src/lib/words.ts and electron/wordKey.ts.
pub fn word_key(text: &str) -> String {
    let lower: String = text.nfc().collect::<String>().to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut space = false;
    for c in lower.chars() {
        if is_js_space(c) {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    out
}

/// JavaScript's `\s`: Unicode white space plus the byte order mark.
fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

fn collapse_spaces(s: &str) -> String {
    s.split(is_js_space).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Keys earlier versions may have written for the same word, newest first.
pub fn legacy_keys(word: &str) -> Vec<String> {
    let lower = word.to_lowercase();
    const KEEP: &str = "ğüşıöçéèêëàâäùûüîïôöÿçñ";
    let latin: String = lower
        .chars()
        .filter(|c| c.is_ascii_alphabetic() || is_js_space(*c) || KEEP.contains(*c) || KEEP.to_uppercase().contains(*c))
        .collect();
    vec![
        collapse_spaces(&lower),
        lower.clone(),
        latin.clone(),
        latin.chars().filter(|c| !is_js_space(*c)).collect(),
    ]
}

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.pragma_update(None, "foreign_keys", "OFF")?;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    db.create_scalar_function("unicode_lower", 1, flags, |ctx| {
        Ok(match ctx.get_raw(0) {
            ValueRef::Text(t) => Some(String::from_utf8_lossy(t).to_lowercase()),
            _ => None,
        })
    })?;
    db.create_scalar_function("word_key", 1, flags, |ctx| {
        Ok(match ctx.get_raw(0) {
            ValueRef::Text(t) => Some(word_key(&String::from_utf8_lossy(t))),
            _ => None,
        })
    })?;
    init(&db)?;
    Ok(db)
}

fn columns(db: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = db.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt.query_map([], |r| r.get::<_, String>("name"))?.collect();
    names
}

fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        r#"
    CREATE TABLE IF NOT EXISTS word_lists (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT NOT NULL,
      description TEXT,
      created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
    );
    CREATE TABLE IF NOT EXISTS words (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      word TEXT NOT NULL,
      translation TEXT NOT NULL,
      source_language TEXT NOT NULL,
      target_language TEXT NOT NULL,
      sentence_context TEXT,
      pdf_name TEXT,
      created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
      mastery_level INTEGER DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS word_list_items (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      word_list_id INTEGER NOT NULL,
      word_id INTEGER NOT NULL,
      added_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
      FOREIGN KEY (word_list_id) REFERENCES word_lists(id) ON DELETE CASCADE,
      FOREIGN KEY (word_id) REFERENCES words(id) ON DELETE CASCADE,
      UNIQUE(word_list_id, word_id)
    );
    CREATE TABLE IF NOT EXISTS quiz_results (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      word_list_id INTEGER NOT NULL,
      score INTEGER NOT NULL,
      total_questions INTEGER NOT NULL,
      quiz_type TEXT NOT NULL,
      completed_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
      FOREIGN KEY (word_list_id) REFERENCES word_lists(id) ON DELETE CASCADE
    );
    CREATE TABLE IF NOT EXISTS user_settings (
      key TEXT PRIMARY KEY,
      value TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS recent_pdfs (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT NOT NULL,
      path TEXT NOT NULL UNIQUE,
      last_opened TIMESTAMP DEFAULT CURRENT_TIMESTAMP
    );
    CREATE TABLE IF NOT EXISTS word_familiarity (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      word_lower TEXT NOT NULL UNIQUE,
      familiarity_level INTEGER DEFAULT 1,
      translation TEXT,
      easiness_factor REAL DEFAULT 2.5,
      interval INTEGER DEFAULT 0,
      repetitions INTEGER DEFAULT 0,
      next_review_date TEXT,
      last_review_date TEXT,
      updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
    );
    "#,
    )?;

    // Migrations, as in the Electron app
    let fam = columns(db, "word_familiarity")?;
    for (col, def) in [
        ("easiness_factor", "REAL DEFAULT 2.5"),
        ("interval", "INTEGER DEFAULT 0"),
        ("repetitions", "INTEGER DEFAULT 0"),
        ("next_review_date", "TEXT"),
        ("last_review_date", "TEXT"),
    ] {
        if !fam.iter().any(|c| c == col) {
            db.execute(&format!("ALTER TABLE word_familiarity ADD COLUMN {col} {def}"), [])?;
        }
    }
    let pdf = columns(db, "recent_pdfs")?;
    if !pdf.iter().any(|c| c == "last_page") {
        db.execute("ALTER TABLE recent_pdfs ADD COLUMN last_page INTEGER DEFAULT 1", [])?;
    }
    if !pdf.iter().any(|c| c == "page_count") {
        db.execute("ALTER TABLE recent_pdfs ADD COLUMN page_count INTEGER", [])?;
    }
    if !columns(db, "word_lists")?.iter().any(|c| c == "color") {
        db.execute("ALTER TABLE word_lists ADD COLUMN color TEXT", [])?;
        let ids: Vec<i64> = db.prepare("SELECT id FROM word_lists ORDER BY id")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        for (i, id) in ids.iter().enumerate() {
            db.execute("UPDATE word_lists SET color = ? WHERE id = ?", params![LIST_COLORS[i % LIST_COLORS.len()], id])?;
        }
    }
    // Phone colors (0xFFRRGGBB) to #RRGGBB
    let bad: Vec<(i64, String)> = db
        .prepare("SELECT id, color FROM word_lists WHERE color LIKE '0x%'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (id, color) in bad {
        if color.len() == 10 {
            db.execute("UPDATE word_lists SET color = ? WHERE id = ?", params![format!("#{}", &color[4..]), id])?;
        }
    }
    db.execute("UPDATE word_familiarity SET next_review_date = ? WHERE next_review_date IS NULL", [today()])?;

    migrate_familiarity_keys(db)?;

    // Progress rows whose word is in no list
    db.execute(
        "DELETE FROM word_familiarity WHERE word_lower NOT IN (
            SELECT word_key(w.word) FROM words w JOIN word_list_items wli ON w.id = wli.word_id)",
        [],
    )?;
    db.execute("INSERT OR IGNORE INTO user_settings (key, value) VALUES ('target_language', 'en')", [])?;
    db.execute("INSERT OR IGNORE INTO user_settings (key, value) VALUES ('theme', 'dark')", [])?;
    Ok(())
}

/// Today's date in UTC as YYYY-MM-DD (what `new Date().toISOString().split('T')[0]` gives).
pub fn today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

struct FamRow {
    id: i64,
    word_lower: String,
    repetitions: i64,
    stamp: String,
}

fn fam_row(r: &Row) -> rusqlite::Result<FamRow> {
    let last: Option<String> = r.get("last_review_date")?;
    let updated: Option<String> = r.get("updated_at")?;
    Ok(FamRow {
        id: r.get("id")?,
        word_lower: r.get("word_lower")?,
        repetitions: r.get::<_, Option<i64>>("repetitions")?.unwrap_or(0),
        stamp: last.or(updated).unwrap_or_default(),
    })
}

/// One-time move of word_familiarity rows onto the shared word_key()
/// (see migrateFamiliarityKeys in electron/main.ts).
fn migrate_familiarity_keys(db: &Connection) -> rusqlite::Result<()> {
    let done: Option<String> = db
        .query_row("SELECT value FROM user_settings WHERE key = 'word_key_version'", [], |r| r.get(0))
        .ok();
    if done.as_deref() == Some("2") {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    let get = |key: &str| -> rusqlite::Result<Option<FamRow>> {
        match db.query_row("SELECT * FROM word_familiarity WHERE word_lower = ?", [key], fam_row) {
            Ok(r) => Ok(Some(r)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    };
    let words: Vec<String> = db.prepare("SELECT DISTINCT word FROM words")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    for word in words {
        let target = word_key(&word);
        if target.is_empty() || get(&target)?.is_some() {
            continue;
        }
        for legacy in legacy_keys(&word) {
            if legacy.is_empty() || legacy == target {
                continue;
            }
            if let Some(row) = get(&legacy)? {
                db.execute("UPDATE word_familiarity SET word_lower = ? WHERE id = ?", params![target, row.id])?;
                break;
            }
        }
    }
    let rows: Vec<FamRow> = db.prepare("SELECT * FROM word_familiarity")?.query_map([], fam_row)?.collect::<Result<_, _>>()?;
    for row in rows {
        let target = word_key(&row.word_lower);
        if target == row.word_lower {
            continue;
        }
        match get(&target)? {
            None => {
                db.execute("UPDATE word_familiarity SET word_lower = ? WHERE id = ?", params![target, row.id])?;
            }
            Some(existing) => {
                let keep_row = row.repetitions > existing.repetitions
                    || (row.repetitions == existing.repetitions && row.stamp > existing.stamp);
                if keep_row {
                    db.execute("DELETE FROM word_familiarity WHERE id = ?", [existing.id])?;
                    db.execute("UPDATE word_familiarity SET word_lower = ? WHERE id = ?", params![target, row.id])?;
                } else {
                    db.execute("DELETE FROM word_familiarity WHERE id = ?", [row.id])?;
                }
            }
        }
    }
    db.execute("INSERT OR REPLACE INTO user_settings (key, value) VALUES ('word_key_version', '2')", [])?;
    tx.commit()
}

/// Deletes words that are in no list, along with their progress.
pub fn delete_orphan_words(db: &Connection, only_ids: Option<&[i64]>) -> rusqlite::Result<()> {
    let base = "SELECT w.id, w.word FROM words w WHERE NOT EXISTS (SELECT 1 FROM word_list_items wli WHERE wli.word_id = w.id)";
    let orphans: Vec<(i64, String)> = match only_ids {
        Some(ids) if !ids.is_empty() => {
            let marks = vec!["?"; ids.len()].join(",");
            let mut stmt = db.prepare(&format!("{base} AND w.id IN ({marks})"))?;
            let r = stmt.query_map(rusqlite::params_from_iter(ids), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
            r
        }
        Some(_) => return Ok(()),
        None => db.prepare(base)?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?,
    };
    for (id, word) in orphans {
        let key = word_key(&word);
        let still_used = db
            .query_row("SELECT 1 FROM words WHERE id != ? AND word_key(word) = ? LIMIT 1", params![id, key], |_| Ok(()))
            .is_ok();
        if !still_used {
            db.execute("DELETE FROM word_familiarity WHERE word_lower = ?", [&key])?;
        }
        db.execute("DELETE FROM words WHERE id = ?", [id])?;
    }
    Ok(())
}

fn value_of(v: ValueRef) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => serde_json::Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::Array(b.iter().map(|x| Value::from(*x)).collect()),
    }
}

fn row_json(row: &Row, names: &[String]) -> rusqlite::Result<Value> {
    let mut obj = Map::with_capacity(names.len());
    for (i, n) in names.iter().enumerate() {
        obj.insert(n.clone(), value_of(row.get_ref(i)?));
    }
    Ok(Value::Object(obj))
}

/// Runs a query and returns each row as a JSON object keyed by column name,
/// the shape better-sqlite3's `.all()` gave the page.
pub fn all<P: Params>(db: &Connection, sql: &str, p: P) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = db.prepare_cached(sql)?;
    let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let rows = stmt.query_map(p, |r| row_json(r, &names))?.collect();
    rows
}

/// Like `all`, for one row (`.get()`): JSON null when there is none.
pub fn one<P: Params>(db: &Connection, sql: &str, p: P) -> rusqlite::Result<Value> {
    Ok(all(db, sql, p)?.into_iter().next().unwrap_or(Value::Null))
}

pub fn setting(db: &Connection, key: &str) -> Option<String> {
    db.query_row("SELECT value FROM user_settings WHERE key = ?", [key], |r| r.get(0)).ok()
}

pub fn set_setting(db: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    db.execute("INSERT OR REPLACE INTO user_settings (key, value) VALUES (?, ?)", [key, value]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_key_matches_js() {
        assert_eq!(word_key("  Hello   World "), "hello world");
        assert_eq!(word_key("İstanbul"), "i̇stanbul");
        assert_eq!(word_key("ΟΔΟΣ"), "οδος");
        assert_eq!(word_key("Cafe\u{301}"), "café");
        assert_eq!(word_key("a\u{feff}b"), "a b");
    }

    #[test]
    fn opens_and_migrates() {
        let db = open(Path::new(":memory:")).unwrap();
        db.execute("INSERT INTO words (word, translation, source_language, target_language) VALUES ('Hello', 'hi', 'en', 'tr')", []).unwrap();
        db.execute("INSERT INTO word_lists (name) VALUES ('a')", []).unwrap();
        db.execute("INSERT INTO word_list_items (word_list_id, word_id) VALUES (1, 1)", []).unwrap();
        let rows = all(&db, "SELECT word_key(word) AS k FROM words", []).unwrap();
        assert_eq!(rows[0]["k"], "hello");
        delete_orphan_words(&db, None).unwrap();
        assert_eq!(all(&db, "SELECT * FROM words", []).unwrap().len(), 1);
    }
}
