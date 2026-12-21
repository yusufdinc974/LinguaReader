// Reads and writes the shared database. The SQL is the same as the Tauri
// commands in src-tauri/src/commands.rs, so all builds keep one data format.

use crate::{db, secrets, srs, translation};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub type Res<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[derive(Clone, Debug)]
pub struct WordList {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub color: String,
    pub count: i64,
}

#[derive(Clone, Debug)]
pub struct Word {
    pub id: i64,
    pub word: String,
    pub translation: String,
    pub source_language: String,
    pub sentence_context: String,
    pub pdf_name: String,
    pub level: i64,
    pub next_review_date: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Book {
    pub name: String,
    pub path: String,
    pub last_page: i64,
    pub page_count: Option<i64>,
    pub last_opened: String,
}

pub struct Store {
    pub app: &'static crate::AppState,
}

impl Store {
    pub fn new(app: &'static crate::AppState) -> Self {
        Self { app }
    }

    /// The database. Hold it only for one statement or transaction: the
    /// background tasks (sync, dictionaries, voices) use it too.
    pub fn c(&self) -> std::sync::MutexGuard<'static, Connection> {
        self.app.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn setting(&self, key: &str) -> Option<String> {
        db::setting(&self.c(), key)
    }

    pub fn set_setting(&self, key: &str, value: &str) {
        let _ = db::set_setting(&self.c(), key, value);
    }

    // ---------- library ----------

    pub fn books(&self) -> Vec<Book> {
        let mut out = Vec::new();
        if let Ok(mut s) = self
            .c()
            .prepare("SELECT name, path, last_page, page_count, COALESCE(last_opened, '') FROM recent_pdfs ORDER BY last_opened DESC LIMIT 50")
        {
            if let Ok(rows) = s.query_map([], |r| {
                Ok(Book {
                    name: r.get(0)?,
                    path: r.get(1)?,
                    last_page: r.get::<_, Option<i64>>(2)?.unwrap_or(1),
                    page_count: r.get(3)?,
                    last_opened: r.get(4)?,
                })
            }) {
                out.extend(rows.flatten());
            }
        }
        out
    }

    pub fn add_book(&self, name: &str, path: &str) {
        let _ = self.c().execute(
            "INSERT INTO recent_pdfs (name, path, last_opened) VALUES (?, ?, CURRENT_TIMESTAMP)
             ON CONFLICT(path) DO UPDATE SET last_opened = CURRENT_TIMESTAMP, name = excluded.name",
            [name, path],
        );
    }

    pub fn remove_book(&self, path: &str) {
        let _ = self.c().execute("DELETE FROM recent_pdfs WHERE path = ?", [path]);
    }

    pub fn progress(&self, path: &str) -> i64 {
        self.c()
            .query_row("SELECT last_page FROM recent_pdfs WHERE path = ?", [path], |r| r.get::<_, Option<i64>>(0))
            .ok()
            .flatten()
            .unwrap_or(1)
            .max(1)
    }

    pub fn set_progress(&self, path: &str, page: i64, page_count: i64) {
        if page >= 1 {
            let _ = self.c().execute(
                "UPDATE recent_pdfs SET last_page = ?, page_count = ? WHERE path = ?",
                params![page, page_count, path],
            );
        }
    }

    // ---------- lists and words ----------

    pub fn lists(&self) -> Vec<WordList> {
        let sql = "SELECT l.id, l.name, COALESCE(l.description, ''), COALESCE(l.color, '#eab308'),
                   (SELECT COUNT(*) FROM word_list_items i WHERE i.word_list_id = l.id)
                   FROM word_lists l ORDER BY l.created_at DESC";
        let mut out = Vec::new();
        if let Ok(mut s) = self.c().prepare(sql) {
            if let Ok(rows) = s.query_map([], |r| {
                Ok(WordList {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    description: r.get(2)?,
                    color: r.get(3)?,
                    count: r.get(4)?,
                })
            }) {
                out.extend(rows.flatten());
            }
        }
        out
    }

    pub fn create_list(&self, name: &str) -> Res<i64> {
        let color = db::LIST_COLORS[rand::random_range(0..db::LIST_COLORS.len())];
        let c = self.c();
        c.execute("INSERT INTO word_lists (name, description, color) VALUES (?, '', ?)", params![name, color]).map_err(err)?;
        Ok(c.last_insert_rowid())
    }

    pub fn rename_list(&self, id: i64, name: &str) {
        let _ = self.c().execute("UPDATE word_lists SET name = ? WHERE id = ?", params![name, id]);
    }

    pub fn delete_list(&self, id: i64) -> Res<()> {
        let c = self.c();
        let tx = c.unchecked_transaction().map_err(err)?;
        let ids: Vec<i64> = c
            .prepare("SELECT word_id FROM word_list_items WHERE word_list_id = ?")
            .and_then(|mut s| s.query_map([id], |r| r.get(0))?.collect())
            .map_err(err)?;
        c.execute("DELETE FROM word_list_items WHERE word_list_id = ?", [id]).map_err(err)?;
        db::delete_orphan_words(&c, Some(&ids)).map_err(err)?;
        c.execute("DELETE FROM word_lists WHERE id = ?", [id]).map_err(err)?;
        tx.commit().map_err(err)
    }

    fn words_query(&self, sql: &str, p: impl rusqlite::Params) -> Vec<Word> {
        let mut out = Vec::new();
        if let Ok(mut s) = self.c().prepare(sql) {
            if let Ok(rows) = s.query_map(p, |r| {
                Ok(Word {
                    id: r.get(0)?,
                    word: r.get(1)?,
                    translation: r.get(2)?,
                    source_language: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    sentence_context: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    pdf_name: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    level: r.get::<_, Option<i64>>(6)?.unwrap_or(1),
                    next_review_date: r.get(7)?,
                })
            }) {
                out.extend(rows.flatten());
            }
        }
        out
    }

    pub fn words(&self, list_id: Option<i64>) -> Vec<Word> {
        const COLS: &str = "w.id, w.word, w.translation, w.source_language, w.sentence_context, w.pdf_name, wf.familiarity_level, wf.next_review_date";
        match list_id {
            Some(id) => self.words_query(
                &format!(
                    "SELECT {COLS} FROM words w JOIN word_list_items wli ON w.id = wli.word_id
                     LEFT JOIN word_familiarity wf ON wf.word_lower = word_key(w.word)
                     WHERE wli.word_list_id = ? ORDER BY wli.added_at DESC"
                ),
                [id],
            ),
            None => self.words_query(
                &format!("SELECT {COLS} FROM words w LEFT JOIN word_familiarity wf ON wf.word_lower = word_key(w.word) ORDER BY w.created_at DESC"),
                [],
            ),
        }
    }

    /// Saves a word (or finds the saved one), puts it in a list and sets its level.
    pub fn save_word(
        &self,
        word: &str,
        translation: &str,
        source_lang: &str,
        target_lang: &str,
        context: &str,
        book: &str,
        list_id: i64,
        level: i64,
    ) -> Res<i64> {
        let sentence: String = context.chars().take(1000).collect();
        let existing: Option<(i64, Option<String>)> = self
            .c()
            .query_row(
                "SELECT id, sentence_context FROM words WHERE word_key(word) = ? LIMIT 1",
                [db::word_key(word)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(err)?;
        let id = match existing {
            Some((id, ctx)) => {
                if !sentence.is_empty() && ctx.as_deref().unwrap_or("").is_empty() {
                    self.c()
                        .execute(
                            "UPDATE words SET sentence_context = ?, pdf_name = COALESCE(NULLIF(pdf_name, ''), ?) WHERE id = ?",
                            params![sentence, book, id],
                        )
                        .map_err(err)?;
                }
                id
            }
            None => {
                let c = self.c();
                c.execute(
                    "INSERT INTO words (word, translation, source_language, target_language, sentence_context, pdf_name) VALUES (?, ?, ?, ?, ?, ?)",
                    params![word, translation, source_lang, target_lang, sentence, book],
                )
                .map_err(err)?;
                c.last_insert_rowid()
            }
        };
        let _ = self
            .c()
            .execute("INSERT INTO word_list_items (word_id, word_list_id) VALUES (?, ?)", [id, list_id]);
        self.set_familiarity(word, level, Some(translation))?;
        Ok(id)
    }

    pub fn set_familiarity(&self, word: &str, level: i64, translation: Option<&str>) -> Res<()> {
        let key = db::word_key(word);
        let current: Option<i64> = self
            .c()
            .query_row("SELECT familiarity_level FROM word_familiarity WHERE word_lower = ?", [&key], |r| r.get(0))
            .optional()
            .map_err(err)?;
        if current == Some(level) {
            return Ok(());
        }
        let (ef, interval, reps) = match level {
            2 => (2.5, 1, 1),
            3 => (2.5, 3, 2),
            4 => (2.6, 7, 3),
            5 => (2.7, 14, 4),
            _ => (2.5, 0, 0),
        };
        let next = (chrono::Utc::now() + chrono::Duration::days(interval)).format("%Y-%m-%d").to_string();
        let translation: Option<String> = match translation {
            Some(t) => Some(t.to_string()),
            None => self
                .c()
                .query_row("SELECT translation FROM word_familiarity WHERE word_lower = ?", [&key], |r| r.get(0))
                .optional()
                .map_err(err)?
                .flatten(),
        };
        self.c()
            .execute(
                "INSERT INTO word_familiarity (word_lower, familiarity_level, translation, easiness_factor, interval, repetitions, next_review_date, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
                 ON CONFLICT(word_lower) DO UPDATE SET
                    familiarity_level = excluded.familiarity_level, translation = excluded.translation,
                    easiness_factor = excluded.easiness_factor, interval = excluded.interval,
                    repetitions = excluded.repetitions, next_review_date = excluded.next_review_date,
                    updated_at = CURRENT_TIMESTAMP",
                params![key, level, translation, ef, interval, reps, next],
            )
            .map_err(err)?;
        Ok(())
    }

    pub fn word_id(&self, word: &str) -> Option<i64> {
        self.c()
            .query_row("SELECT id FROM words WHERE word_key(word) = ? LIMIT 1", [db::word_key(word)], |r| r.get(0))
            .ok()
    }

    pub fn delete_word(&self, id: i64) -> Res<()> {
        let word: Option<String> = self
            .c()
            .query_row("SELECT word FROM words WHERE id = ?", [id], |r| r.get(0))
            .optional()
            .map_err(err)?;
        if let Some(w) = word {
            self.c()
                .execute("DELETE FROM word_familiarity WHERE word_lower = ?", [db::word_key(&w)])
                .map_err(err)?;
        }
        self.c().execute("DELETE FROM word_list_items WHERE word_id = ?", [id]).map_err(err)?;
        self.c().execute("DELETE FROM words WHERE id = ?", [id]).map_err(err)?;
        Ok(())
    }

    pub fn remove_from_list(&self, word_id: i64, list_id: i64) -> Res<()> {
        let c = self.c();
        let tx = c.unchecked_transaction().map_err(err)?;
        c.execute("DELETE FROM word_list_items WHERE word_id = ? AND word_list_id = ?", [word_id, list_id]).map_err(err)?;
        db::delete_orphan_words(&c, Some(&[word_id])).map_err(err)?;
        tx.commit().map_err(err)
    }

    /// word_key → (list color, level) for highlighting. The newest list wins.
    pub fn word_colors(&self, shown: &[i64]) -> Vec<(String, String)> {
        let base = "SELECT word_key(w.word), l.color FROM words w JOIN word_list_items wli ON w.id = wli.word_id JOIN word_lists l ON wli.word_list_id = l.id";
        let sql = if shown.is_empty() {
            format!("{base} ORDER BY l.created_at DESC")
        } else {
            format!(
                "{base} WHERE l.id IN ({}) ORDER BY l.created_at DESC",
                shown.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")
            )
        };
        let mut out = Vec::new();
        if let Ok(mut s) = self.c().prepare(&sql) {
            if let Ok(rows) = s.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_else(|| "#eab308".into())))
            }) {
                out.extend(rows.flatten());
            }
        }
        out
    }

    /// Saved words and the language each was saved in, for finding their other forms.
    pub fn word_langs(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if let Ok(mut s) = self.c().prepare("SELECT DISTINCT word_key(word), COALESCE(source_language, '') FROM words") {
            if let Ok(rows) = s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
                out.extend(rows.flatten());
            }
        }
        out
    }

    pub fn levels(&self) -> std::collections::HashMap<String, i64> {
        let mut out = std::collections::HashMap::new();
        if let Ok(mut s) = self.c().prepare("SELECT word_lower, familiarity_level FROM word_familiarity") {
            if let Ok(rows) = s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(1)))) {
                out.extend(rows.flatten());
            }
        }
        out
    }

    // ---------- review ----------

    pub fn due_keys(&self) -> std::collections::HashSet<String> {
        let mut out = std::collections::HashSet::new();
        if let Ok(mut s) = self
            .c()
            .prepare("SELECT word_lower FROM word_familiarity WHERE next_review_date IS NULL OR DATE(next_review_date) <= DATE(?)")
        {
            if let Ok(rows) = s.query_map([db::today()], |r| r.get::<_, String>(0)) {
                out.extend(rows.flatten());
            }
        }
        out
    }

    pub fn srs_state(&self, word: &str) -> Option<srs::State> {
        self.c()
            .query_row(
                "SELECT easiness_factor, interval, repetitions, next_review_date, last_review_date, familiarity_level FROM word_familiarity WHERE word_lower = ?",
                [db::word_key(word)],
                |r| {
                    Ok(srs::State {
                        easiness_factor: r.get(0)?,
                        interval: r.get(1)?,
                        repetitions: r.get(2)?,
                        next_review_date: r.get(3)?,
                        last_review_date: r.get(4)?,
                        familiarity_level: r.get(5)?,
                    })
                },
            )
            .ok()
    }

    pub fn grade(&self, word: &str, grade: u8) {
        let Some(state) = self.srs_state(word) else {
            return;
        };
        let u = srs::schedule(&state, grade, chrono::Utc::now());
        let _ = self.c().execute(
            "UPDATE word_familiarity SET easiness_factor = ?, interval = ?, repetitions = ?, next_review_date = ?,
                last_review_date = CURRENT_TIMESTAMP, familiarity_level = ?, updated_at = CURRENT_TIMESTAMP
             WHERE word_lower = ?",
            params![u.easiness_factor, u.interval, u.repetitions, u.next_review_date, u.level, db::word_key(word)],
        );
    }

    // ---------- translation settings ----------

    pub fn translation_config(&self) -> translation::Config {
        match db::setting(&self.c(), "translation_config") {
            Some(raw) => translation::sanitize(&serde_json::from_str(&raw).unwrap_or(Value::Null)),
            None => {
                let has_deepl = self
                    .c()
                    .query_row(
                        "SELECT 1 FROM user_settings WHERE key IN ('deepl_api_key', 'deepl_api_key_enc', 'deepl_api_key_keychain')",
                        [],
                        |_| Ok(()),
                    )
                    .is_ok();
                translation::sanitize(&json!({ "provider": if has_deepl { "deepl" } else { "mymemory" } }))
            }
        }
    }

    pub fn set_translation_config(&self, config: &translation::Config) {
        let clean = translation::sanitize(&serde_json::to_value(config).unwrap_or(Value::Null));
        if let Ok(s) = serde_json::to_string(&clean) {
            let _ = db::set_setting(&self.c(), "translation_config", &s);
        }
    }

    pub fn provider_keys(&self) -> Vec<(String, Option<String>)> {
        secrets::NAMES.iter().map(|(p, n)| (p.to_string(), secrets::get(&self.c(), n))).collect()
    }

    pub fn key_hint(&self, provider: &str) -> Option<String> {
        let name = secrets::name_for(provider)?;
        let s = secrets::status(&self.c(), name);
        s["saved"].as_bool().unwrap_or(false).then(|| s["hint"].as_str().unwrap_or("").to_string())
    }

    pub fn set_provider_key(&self, provider: &str, key: &str) -> Res<()> {
        let name = secrets::name_for(provider).ok_or("Unknown provider")?;
        let key = translation::clean_api_key(key);
        if !key.is_empty() && (!secrets::plausible_api_key(&key) || (provider == "deepl" && !secrets::plausible_deepl_key(&key))) {
            return Err("That doesn't look like this provider's key.".into());
        }
        secrets::set(&self.c(), name, &key)
    }
}
