// Anki decks (.apkg) in and out, ported from electron/anki.ts.
//
// Export writes the classic collection.anki2 layout, which every Anki version
// imports (and AnkiDroid / AnkiMobile too). Import reads both that and the
// newer collection.anki21b (zstd-compressed) that Anki 2.1.50+ writes.

use crate::{db, AppState};
use regex::Regex;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const DAY: i64 = 86400;
const MAX_INTERVAL: i64 = 365;
const SEP: char = '\x1f';
/// One note type for every LinguaReader deck, so re-imports update in place.
const MODEL_ID: i64 = 1764150000001;
const NOT_A_DECK: &str = "This file isn't an Anki deck. In Anki, use File → Export and choose “Anki Deck Package (*.apkg)”.";

const CSS: &str = r#".card { font-family: Georgia, "Times New Roman", serif; font-size: 22px; text-align: center; color: #1f1d1a; background: #fbfaf7; }
.word { font-size: 34px; margin: 12px 0; }
.sentence { font-size: 17px; font-style: italic; color: #6b675f; margin-top: 14px; }
.sentence b { color: #1f1d1a; }
.translation { font-size: 24px; }
.source { font-size: 13px; color: #9a958b; margin-top: 18px; font-family: system-ui, sans-serif; }
.nightMode .card, .card.nightMode { color: #ecebe8; background: #1d1c1a; }
.nightMode .sentence b { color: #ecebe8; }"#;
const QFMT: &str = "<div class=\"word\">{{Word}}</div>\n{{#Sentence}}<div class=\"sentence\">{{Sentence}}</div>{{/Sentence}}";
const AFMT: &str = "{{FrontSide}}\n<hr id=\"answer\">\n<div class=\"translation\">{{Translation}}</div>\n{{#Source}}<div class=\"source\">{{Source}}</div>{{/Source}}";

pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The sentence with the word in bold (case-insensitive, every occurrence).
fn mark_word(sentence: &str, word: &str) -> String {
    let html = escape_html(sentence);
    let w = escape_html(word.trim());
    if w.is_empty() {
        return html;
    }
    match Regex::new(&format!("(?i){}", regex::escape(&w))) {
        Ok(re) => re.replace_all(&html, |c: &regex::Captures| format!("<b>{}</b>", &c[0])).into_owned(),
        Err(_) => html,
    }
}

const BASE91: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!#$%&()*+,-./:;<=>?@[]^_`{|}~";

fn sha256_u64(s: &str) -> u64 {
    let d = Sha256::digest(s.as_bytes());
    u64::from_be_bytes(d[..8].try_into().unwrap())
}

/// Anki-style note id: the same word and translation always get the same one.
pub fn guid_for(values: &[&str]) -> String {
    let mut n = sha256_u64(&values.join("__"));
    let mut out = Vec::new();
    while n > 0 {
        out.push(BASE91[(n % 91) as usize]);
        n /= 91;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

/// First 8 hex digits of the SHA-1 of the sort field, as Anki computes it.
fn checksum(text: &str) -> i64 {
    let d = Sha1::digest(text.as_bytes());
    u32::from_be_bytes(d[..4].try_into().unwrap()) as i64
}

fn iso_day(t: chrono::DateTime<chrono::Utc>) -> String {
    t.format("%Y-%m-%d").to_string()
}

/// Days from today until an ISO date; negative when overdue.
fn days_until(iso: &str, now: chrono::DateTime<chrono::Utc>) -> i64 {
    match chrono::NaiveDate::parse_from_str(iso.get(..10).unwrap_or(iso), "%Y-%m-%d") {
        Ok(d) => (d - now.date_naive()).num_days(),
        Err(_) => 0,
    }
}

fn temp_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("linguareader-{tag}-{}-{}.sqlite", std::process::id(), rand::random::<u64>()))
}

/// Builds an .apkg file (a zip) with one deck holding the given words
/// (rows from backup::export_rows).
pub fn build_apkg(deck_name: &str, rows: &[Value]) -> Result<Vec<u8>, String> {
    build_apkg_at(deck_name, rows, chrono::Utc::now())
}

fn build_apkg_at(deck_name: &str, rows: &[Value], now: chrono::DateTime<chrono::Utc>) -> Result<Vec<u8>, String> {
    let file = temp_path("apkg");
    let result = (|| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let db = Connection::open(&file)?;
        fill_collection(&db, deck_name, rows, now)?;
        drop(db);
        Ok(std::fs::read(&file)?)
    })();
    let _ = std::fs::remove_file(&file);
    let collection = result.map_err(|e| e.to_string())?;
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).compression_level(Some(6));
    zip.start_file("collection.anki2", opts).map_err(|e| e.to_string())?;
    zip.write_all(&collection).map_err(|e| e.to_string())?;
    zip.start_file("media", opts).map_err(|e| e.to_string())?;
    zip.write_all(b"{}").map_err(|e| e.to_string())?;
    zip.finish().map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

fn fill_collection(db: &Connection, deck_name: &str, rows: &[Value], now: chrono::DateTime<chrono::Utc>) -> rusqlite::Result<()> {
    let now_s = now.timestamp();
    let now_ms = now.timestamp_millis();
    // The collection "started" a year ago, so overdue cards still get a due day >= 0
    let crt = now_s - 365 * DAY;
    let today = 365;
    let deck_id = (sha256_u64(&format!("deck:{deck_name}")) & ((1u64 << 40) - 1)) as i64 + 1;

    db.execute_batch(
        "CREATE TABLE col (id integer primary key, crt integer not null, mod integer not null, scm integer not null, ver integer not null,
            dty integer not null, usn integer not null, ls integer not null, conf text not null, models text not null,
            decks text not null, dconf text not null, tags text not null);
        CREATE TABLE notes (id integer primary key, guid text not null, mid integer not null, mod integer not null, usn integer not null,
            tags text not null, flds text not null, sfld integer not null, csum integer not null, flags integer not null, data text not null);
        CREATE TABLE cards (id integer primary key, nid integer not null, did integer not null, ord integer not null, mod integer not null,
            usn integer not null, type integer not null, queue integer not null, due integer not null, ivl integer not null,
            factor integer not null, reps integer not null, lapses integer not null, left integer not null, odue integer not null,
            odid integer not null, flags integer not null, data text not null);
        CREATE TABLE revlog (id integer primary key, cid integer not null, usn integer not null, ease integer not null, ivl integer not null,
            lastIvl integer not null, factor integer not null, time integer not null, type integer not null);
        CREATE TABLE graves (usn integer not null, oid integer not null, type integer not null);
        CREATE INDEX ix_notes_usn on notes (usn);
        CREATE INDEX ix_cards_usn on cards (usn);
        CREATE INDEX ix_revlog_usn on revlog (usn);
        CREATE INDEX ix_cards_nid on cards (nid);
        CREATE INDEX ix_cards_sched on cards (did, queue, due);
        CREATE INDEX ix_revlog_cid on revlog (cid);
        CREATE INDEX ix_notes_csum on notes (csum);",
    )?;
    let deck = |id: i64, name: &str| {
        json!({ "id": id, "name": name, "desc": "", "mod": now_s, "usn": -1, "collapsed": false, "browserCollapsed": false, "dyn": 0, "conf": 1,
            "extendNew": 0, "extendRev": 50, "newToday": [0, 0], "revToday": [0, 0], "lrnToday": [0, 0], "timeToday": [0, 0] })
    };
    let flds: Vec<Value> = ["Word", "Translation", "Sentence", "Source"]
        .iter()
        .enumerate()
        .map(|(ord, name)| json!({ "name": name, "ord": ord, "sticky": false, "rtl": false, "font": "Arial", "size": 20, "media": [] }))
        .collect();
    let model = json!({
        "id": MODEL_ID, "name": "LinguaReader", "type": 0, "mod": now_s, "usn": -1, "sortf": 0, "did": deck_id, "flds": flds,
        "tmpls": [{ "name": "Word → Translation", "ord": 0, "qfmt": QFMT, "afmt": AFMT, "did": null, "bqfmt": "", "bafmt": "", "bfont": "", "bsize": 0 }],
        "css": CSS,
        "latexPre": "\\documentclass[12pt]{article}\n\\special{papersize=3in,5in}\n\\usepackage[utf8]{inputenc}\n\\usepackage{amssymb,amsmath}\n\\pagestyle{empty}\n\\setlength{\\parindent}{0in}\n\\begin{document}\n",
        "latexPost": "\\end{document}", "latexsvg": false, "req": [[0, "all", [0]]], "tags": [], "vers": [],
    });
    let dconf = json!({ "1": {
        "id": 1, "name": "Default", "mod": 0, "usn": 0, "maxTaken": 60, "autoplay": true, "timer": 0, "replayq": true, "dyn": false,
        "new": { "bury": true, "delays": [1, 10], "initialFactor": 2500, "ints": [1, 4, 7], "order": 1, "perDay": 20, "separate": true },
        "lapse": { "delays": [10], "leechAction": 0, "leechFails": 8, "minInt": 1, "mult": 0 },
        "rev": { "bury": true, "ease4": 1.3, "fuzz": 0.05, "ivlFct": 1, "maxIvl": 36500, "minSpace": 1, "perDay": 200 },
    }});
    let conf = json!({ "activeDecks": [1], "curDeck": 1, "newSpread": 0, "collapseTime": 1200, "timeLim": 0, "estTimes": true, "dueCounts": true,
        "curModel": MODEL_ID.to_string(), "nextPos": rows.len() + 1, "sortType": "noteFld", "sortBackwards": false, "addToCur": true });
    let mut models = serde_json::Map::new();
    models.insert(MODEL_ID.to_string(), model);
    let mut decks = serde_json::Map::new();
    decks.insert("1".into(), deck(1, "Default"));
    decks.insert(deck_id.to_string(), deck(deck_id, deck_name));
    db.execute(
        "INSERT INTO col VALUES (1, ?, ?, ?, 11, 0, 0, 0, ?, ?, ?, ?, '{}')",
        params![crt, now_ms, now_ms, conf.to_string(), Value::Object(models).to_string(), Value::Object(decks).to_string(), dconf.to_string()],
    )?;

    let tx = db.unchecked_transaction()?;
    let mut id = now_ms;
    let mut pos = 0;
    let mut seen = HashSet::new();
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    for r in rows {
        let word = s(&r["word"]).trim().to_string();
        if word.is_empty() {
            continue;
        }
        let translation = s(&r["translation"]);
        let guid = guid_for(&["linguareader", &word, &translation]);
        if !seen.insert(guid.clone()) {
            continue;
        }
        let pdf = s(&r["pdf_name"]);
        let source = if !pdf.is_empty() && pdf != "imported" { SOURCE_EXT.replace(&pdf, "").into_owned() } else { String::new() };
        let sentence = s(&r["sentence_context"]);
        let fields = [escape_html(&word), escape_html(&translation), if sentence.is_empty() { String::new() } else { mark_word(&sentence, &word) }, escape_html(&source)];
        let lang = s(&r["source_language"]);
        let tags = if !lang.is_empty() && lang != "auto" { format!(" linguareader {} ", TAG_CHARS.replace_all(&lang, "_")) } else { " linguareader ".into() };
        let note_id = id;
        id += 1;
        db.execute(
            "INSERT INTO notes VALUES (?, ?, ?, ?, -1, ?, ?, ?, ?, 0, '')",
            params![note_id, guid, MODEL_ID, now_s, tags, fields.join(&SEP.to_string()), fields[0], checksum(&word)],
        )?;
        let ivl = r["interval"].as_f64().unwrap_or(0.0).round().max(0.0) as i64;
        if ivl > 0 {
            // A word in review: Anki shows it again on our next review day
            let due = today + r["next_review_date"].as_str().filter(|d| !d.is_empty()).map(|d| days_until(d, now)).unwrap_or(ivl);
            let ef = r["easiness_factor"].as_f64().filter(|f| *f != 0.0).unwrap_or(2.5);
            let factor = (ef.clamp(1.3, 3.0) * 1000.0).round() as i64;
            let reps = r["repetitions"].as_i64().unwrap_or(1).max(1);
            db.execute("INSERT INTO cards VALUES (?, ?, ?, 0, ?, -1, 2, 2, ?, ?, ?, ?, 0, 0, 0, 0, 0, '')", params![id, note_id, deck_id, now_s, due.max(0), ivl, factor, reps])?;
        } else {
            db.execute("INSERT INTO cards VALUES (?, ?, ?, 0, ?, -1, 0, 0, ?, 0, 0, 0, 0, 0, 0, 0, 0, '')", params![id, note_id, deck_id, now_s, pos])?;
            pos += 1;
        }
        id += 1;
    }
    tx.commit()
}

static SOURCE_EXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.(pdf|epub|cbz|zip|png|jpe?g|webp|gif|bmp|avif)$").unwrap());
static TAG_CHARS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[\s"]+"#).unwrap());

// ---------------------------------------------------------------- import

#[derive(Clone, Debug)]
pub struct Card {
    kind: i64,
    queue: i64,
    due: i64,
    ivl: i64,
    factor: i64,
    reps: i64,
}

pub struct Note {
    note_type: i64,
    fields: Vec<String>,
    decks: Vec<i64>,
    card: Option<Card>,
}

pub struct Package {
    crt: i64,
    decks: Vec<(i64, String, usize)>,
    note_types: Vec<(i64, String, Vec<String>, usize)>,
    notes: Vec<Note>,
}

/// Reads an .apkg (or .colpkg, or a bare collection file).
pub fn read_apkg(data: &[u8]) -> Result<Package, String> {
    let mut files: HashMap<String, Vec<u8>> = HashMap::new();
    if data.starts_with(b"SQLite format 3\0") {
        files.insert("collection.anki2".into(), data.to_vec());
    } else {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(data)).map_err(|_| NOT_A_DECK.to_string())?;
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).map_err(|_| NOT_A_DECK.to_string())?;
            let name = f.name().rsplit('/').next().unwrap_or("").to_string();
            // The collection may sit in a folder when the file was re-zipped by hand
            if name.starts_with("collection.anki2") {
                let mut buf = Vec::new();
                f.read_to_end(&mut buf).map_err(|_| NOT_A_DECK.to_string())?;
                files.insert(name, buf);
            }
        }
    }
    let bytes = if let Some(b) = files.get("collection.anki21b") {
        zstd::decode_all(&b[..]).map_err(|e| e.to_string())?
    } else if let Some(b) = files.get("collection.anki21").or(files.get("collection.anki2")) {
        b.clone()
    } else {
        return Err(NOT_A_DECK.into());
    };
    let file = temp_path("anki-in");
    std::fs::write(&file, &bytes).map_err(|e| e.to_string())?;
    let result = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| e.to_string()).and_then(|db| read_collection(&db).map_err(|e| e.to_string()));
    let _ = std::fs::remove_file(&file);
    result
}

fn has_table(db: &Connection, name: &str) -> bool {
    db.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?", [name], |_| Ok(())).is_ok()
}

fn read_collection(db: &Connection) -> rusqlite::Result<Package> {
    let col = db::one(db, "SELECT * FROM col LIMIT 1", [])?;
    let crt = col["crt"].as_i64().unwrap_or(0);
    let mut types: BTreeMap<i64, (String, Vec<String>)> = BTreeMap::new();
    let mut deck_names: HashMap<i64, String> = HashMap::new();
    if has_table(db, "notetypes") && has_table(db, "fields") {
        // Anki 2.1.28+ schema
        for r in db::all(db, "SELECT id, name FROM notetypes", [])? {
            types.insert(r["id"].as_i64().unwrap_or(0), (r["name"].as_str().unwrap_or("").into(), vec![]));
        }
        for r in db::all(db, "SELECT ntid, ord, name FROM fields ORDER BY ntid, ord", [])? {
            if let Some(t) = types.get_mut(&r["ntid"].as_i64().unwrap_or(0)) {
                t.1.push(r["name"].as_str().unwrap_or("").into());
            }
        }
    } else if let Some(models) = col["models"].as_str().and_then(|m| serde_json::from_str::<Value>(m).ok()) {
        for m in models.as_object().into_iter().flat_map(|o| o.values()) {
            let mut flds: Vec<(i64, String)> = m["flds"].as_array().into_iter().flatten().map(|f| (f["ord"].as_i64().unwrap_or(0), f["name"].as_str().unwrap_or("").to_string())).collect();
            flds.sort_by_key(|f| f.0);
            types.insert(json_id(&m["id"]), (m["name"].as_str().unwrap_or("").into(), flds.into_iter().map(|f| f.1).collect()));
        }
    }
    if has_table(db, "decks") {
        for r in db::all(db, "SELECT id, name FROM decks", [])? {
            deck_names.insert(r["id"].as_i64().unwrap_or(0), r["name"].as_str().unwrap_or("").split(SEP).collect::<Vec<_>>().join("::"));
        }
    } else if let Some(decks) = col["decks"].as_str().and_then(|m| serde_json::from_str::<Value>(m).ok()) {
        for d in decks.as_object().into_iter().flat_map(|o| o.values()) {
            deck_names.insert(json_id(&d["id"]), d["name"].as_str().unwrap_or("").into());
        }
    }

    // Each note's first card (lowest template), and every deck it has cards in
    let mut cards: HashMap<i64, (i64, Card)> = HashMap::new();
    let mut note_decks: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut stmt = db.prepare("SELECT nid, did, odid, ord, type, queue, due, odue, ivl, factor, reps FROM cards")?;
    let mut q = stmt.query([])?;
    while let Some(c) = q.next()? {
        let g = |i: usize| c.get::<_, Option<i64>>(i).map(|v| v.unwrap_or(0));
        let (nid, did, odid, ord) = (g(0)?, g(1)?, g(2)?, g(3)?);
        // A card in a filtered deck really belongs to its original deck
        let deck = if odid != 0 { odid } else { did };
        let ds = note_decks.entry(nid).or_default();
        if !ds.contains(&deck) {
            ds.push(deck);
        }
        if cards.get(&nid).map(|(o, _)| ord < *o).unwrap_or(true) {
            cards.insert(nid, (ord, Card { kind: g(4)?, queue: g(5)?, due: if odid != 0 { g(7)? } else { g(6)? }, ivl: g(8)?, factor: g(9)?, reps: g(10)? }));
        }
    }
    let mut notes = Vec::new();
    let mut stmt = db.prepare("SELECT id, mid, flds FROM notes ORDER BY id")?;
    let mut q = stmt.query([])?;
    while let Some(n) = q.next()? {
        let id: i64 = n.get(0)?;
        let flds: String = n.get::<_, Option<String>>(2)?.unwrap_or_default();
        notes.push(Note {
            note_type: n.get(1)?,
            fields: flds.split(SEP).map(String::from).collect(),
            decks: note_decks.get(&id).cloned().unwrap_or_default(),
            card: cards.get(&id).map(|(_, c)| c.clone()),
        });
    }
    let mut deck_count: BTreeMap<i64, usize> = BTreeMap::new();
    let mut type_count: BTreeMap<i64, usize> = BTreeMap::new();
    for n in &notes {
        for d in &n.decks {
            *deck_count.entry(*d).or_default() += 1;
        }
        *type_count.entry(n.note_type).or_default() += 1;
    }
    let mut decks: Vec<(i64, String, usize)> = deck_count.into_iter().map(|(id, c)| (id, deck_names.get(&id).cloned().unwrap_or_else(|| "Deck".into()), c)).collect();
    decks.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
    let note_types = type_count
        .into_iter()
        .map(|(id, c)| {
            let (name, fields) = types.get(&id).cloned().unwrap_or_else(|| ("Note".into(), vec![]));
            (id, name, fields, c)
        })
        .collect();
    Ok(Package { crt, decks, note_types, notes })
}

fn json_id(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0)
}

static SOUND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[sound:[^\]]*\]").unwrap());
static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<script[\s\S]*?</script>|<style[\s\S]*?</style>").unwrap());
static BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>|</?(div|p|li|tr|td|h\d)\b[^>]*>").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
static ENTITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)&(#x[0-9a-f]+|#\d+|[a-z]+);").unwrap());
static CLOZE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{c\d+::([\s\S]*?)(::[\s\S]*?)?\}\}").unwrap());
static HAN_BRACKET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Han}\[").unwrap());
static FURIGANA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" ?([^\s\[\]]*\p{Han}[^\s\[\]]*)\[[^\]]*\]").unwrap());
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

/// A field's text without the HTML: sounds, pictures and tags are dropped,
/// cloze deletions show their answer, and furigana (日本[にほん]) is dropped.
pub fn anki_text(html: &str) -> String {
    let s = SOUND.replace_all(html, " ");
    let s = SCRIPT.replace_all(&s, " ");
    let s = BLOCK.replace_all(&s, " ");
    let s = TAG.replace_all(&s, "");
    let s = ENTITY.replace_all(&s, |c: &regex::Captures| {
        let e = &c[1];
        if let Some(num) = e.strip_prefix('#') {
            let code = if let Some(h) = num.strip_prefix(['x', 'X']) { u32::from_str_radix(h, 16).ok() } else { num.parse().ok() };
            return code.filter(|c| *c > 0).and_then(char::from_u32).map(String::from).unwrap_or_else(|| c[0].to_string());
        }
        match e.to_lowercase().as_str() {
            "amp" => "&", "lt" => "<", "gt" => ">", "quot" => "\"", "apos" => "'", "nbsp" => " ",
            _ => return c[0].to_string(),
        }
        .to_string()
    });
    let mut s = CLOZE.replace_all(&s, "$1").into_owned();
    if HAN_BRACKET.is_match(&s) {
        s = FURIGANA.replace_all(&s, "$1").into_owned();
    }
    SPACES.replace_all(&s, " ").trim().to_string()
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct FieldMap {
    pub word: i64,
    pub translation: i64,
    pub sentence: i64,
}

static GUESS_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(front|word|words?\s*\(?target|target|expression|vocab|vocabulary|term|kanji|hanzi|lemma|headword|question)").unwrap());
static GUESS_TRANSLATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(back|meaning|translation|definition|english|gloss|answer)").unwrap());
static GUESS_SENTENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(sentence|example|context|usage)").unwrap());

/// Which fields most likely hold the word, its translation and an example sentence.
pub fn guess_fields(fields: &[String], samples: &[&Vec<String>]) -> FieldMap {
    let usable = |i: usize| samples.is_empty() || samples.iter().any(|s| !anki_text(s.get(i).map(String::as_str).unwrap_or("")).is_empty());
    let find = |re: &Regex, skip: &[i64]| fields.iter().enumerate().position(|(i, f)| !skip.contains(&(i as i64)) && re.is_match(f.trim()) && usable(i)).map(|i| i as i64).unwrap_or(-1);
    let mut word = find(&GUESS_WORD, &[]);
    if word < 0 {
        word = (0..fields.len()).position(usable).map(|i| i as i64).unwrap_or(-1);
    }
    if word < 0 {
        word = 0;
    }
    let mut translation = find(&GUESS_TRANSLATION, &[word]);
    if translation < 0 {
        translation = (0..fields.len()).position(|i| i as i64 != word && usable(i) && !GUESS_SENTENCE.is_match(&fields[i])).map(|i| i as i64).unwrap_or(-1);
    }
    if translation < 0 {
        translation = if fields.len() > 1 { if word == 0 { 1 } else { 0 } } else { word };
    }
    let sentence = find(&GUESS_SENTENCE, &[word, translation]);
    FieldMap { word, translation, sentence }
}

/// Level shown in the app, from how far out the word is scheduled (as src/lib/srs.ts).
pub fn level_from_interval(interval: i64) -> i64 {
    match interval {
        i if i <= 0 => 1,
        i if i < 3 => 2,
        i if i < 21 => 3,
        i if i < 90 => 4,
        _ => 5,
    }
}

pub struct Progress {
    interval: i64,
    ef: f64,
    reps: i64,
    next: String,
    level: i64,
}

/// The app's progress for a word, from its Anki card.
fn progress_of(card: &Option<Card>, crt: i64, now: chrono::DateTime<chrono::Utc>) -> Option<Progress> {
    let card = card.as_ref().filter(|c| c.kind != 0)?;
    let today = iso_day(now);
    let ef = (if card.factor > 0 { card.factor as f64 / 1000.0 } else { 2.5 }).clamp(1.3, 3.0);
    let reps = card.reps.max(1);
    // Learning or relearning: seen, but due again soon
    if card.kind == 1 || card.ivl <= 0 {
        return Some(Progress { interval: 0, ef, reps, next: today, level: 2 });
    }
    let interval = card.ivl.min(MAX_INTERVAL);
    let mut next = today;
    // Review cards count their due day from the collection's creation
    if card.kind == 2 && card.queue != 1 && card.queue != 3 && crt > 0 {
        if let Some(d) = chrono::DateTime::from_timestamp(crt + card.due * DAY, 0) {
            next = iso_day(d);
        }
        // Never further out than the capped interval
        let max = iso_day(now + chrono::Duration::days(interval));
        if next > max {
            next = max;
        }
    }
    Some(Progress { interval, ef, reps, next, level: level_from_interval(interval) })
}

pub struct ImportedWord {
    word: String,
    translation: String,
    sentence: String,
    deck: String,
    srs: Option<Progress>,
}

fn cut(s: String, n: usize) -> String {
    // JS .slice counts UTF-16 units; close enough to cut by characters here
    if s.chars().count() > n { s.chars().take(n).collect() } else { s }
}

/// The words to import: notes in the chosen decks (all when `decks` is None),
/// with fields picked per note type. The same word and translation only once.
fn words_from(pkg: &Package, maps: &HashMap<i64, FieldMap>, decks: Option<&[i64]>, keep_progress: bool, now: chrono::DateTime<chrono::Utc>) -> Vec<ImportedWord> {
    let names: HashMap<i64, &String> = pkg.decks.iter().map(|d| (d.0, &d.1)).collect();
    let want: Option<HashSet<i64>> = decks.map(|d| d.iter().copied().collect());
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let field = |n: &Note, i: i64| if i >= 0 { n.fields.get(i as usize).map(|f| anki_text(f)).unwrap_or_default() } else { String::new() };
    for n in &pkg.notes {
        if let Some(w) = &want {
            if !n.decks.iter().any(|d| w.contains(d)) {
                continue;
            }
        }
        let Some(map) = maps.get(&n.note_type) else { continue };
        let word = cut(field(n, map.word), 200);
        if word.is_empty() {
            continue;
        }
        let translation = if map.translation >= 0 && map.translation != map.word { cut(field(n, map.translation), 1000) } else { String::new() };
        if !seen.insert(format!("{word}\n{translation}")) {
            continue;
        }
        let deck_id = match &want {
            Some(w) => n.decks.iter().find(|d| w.contains(d)).copied(),
            None => n.decks.first().copied(),
        };
        out.push(ImportedWord {
            word,
            translation,
            sentence: cut(field(n, map.sentence), 1000),
            deck: deck_id.and_then(|d| names.get(&d)).map(|s| s.to_string()).unwrap_or_default(),
            srs: if keep_progress { progress_of(&n.card, pkg.crt, now) } else { None },
        });
    }
    out
}

/// Reads a deck and keeps it for anki_import; the summary is for the import dialog.
pub fn open_file(state: &AppState, path: &Path) -> Value {
    let pkg = match std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| read_apkg(&b)) {
        Ok(p) => p,
        Err(e) => return json!({ "success": false, "error": e }),
    };
    if pkg.notes.is_empty() {
        return json!({ "success": false, "error": "This deck has no cards." });
    }
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let file_name = DECK_EXT.replace(&file_name, "").into_owned();
    let note_types: Vec<Value> = pkg
        .note_types
        .iter()
        .map(|(id, name, fields, count)| {
            let samples: Vec<&Vec<String>> = pkg.notes.iter().filter(|n| n.note_type == *id).take(20).map(|n| &n.fields).collect();
            let shown: Vec<Vec<String>> = samples.iter().take(3).map(|f| f.iter().map(|v| anki_text(v).chars().take(160).collect()).collect()).collect();
            json!({ "id": id, "name": name, "fields": fields, "notes": count, "guess": guess_fields(fields, &samples), "samples": shown })
        })
        .collect();
    let decks: Vec<Value> = pkg.decks.iter().map(|(id, name, n)| json!({ "id": id, "name": name, "notes": n })).collect();
    let studied = pkg.notes.iter().filter(|n| n.card.as_ref().map(|c| c.kind != 0).unwrap_or(false)).count();
    *state.anki_pending.lock().unwrap() = Some(pkg);
    json!({ "success": true, "fileName": file_name, "decks": decks, "noteTypes": note_types, "studied": studied })
}

static DECK_EXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(\.(apkg|colpkg|anki2|anki21|zip))+$").unwrap());
static LANG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z]{2,3}(-[A-Za-z0-9]+)?$|^auto$").unwrap());

/// Adds the chosen words to a list (a new one when list_id is missing).
pub fn import(state: &AppState, opts: &Value) -> Value {
    let pending = state.anki_pending.lock().unwrap();
    let Some(pkg) = pending.as_ref() else { return json!({ "success": false, "error": "Choose the deck again." }) };
    let Some(raw_maps) = opts["maps"].as_object() else { return json!({ "success": false, "error": "Invalid request" }) };
    let field = |v: &Value| v.as_i64().filter(|n| (-1..1000).contains(n)).unwrap_or(-1);
    let maps: HashMap<i64, FieldMap> = raw_maps
        .iter()
        .filter(|(_, m)| m.is_object())
        .filter_map(|(k, m)| Some((k.parse().ok()?, FieldMap { word: field(&m["word"]).max(0), translation: field(&m["translation"]), sentence: field(&m["sentence"]) })))
        .collect();
    let decks: Option<Vec<i64>> = opts["decks"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect());
    let lang = opts["lang"].as_str().filter(|l| LANG.is_match(l)).unwrap_or("auto");
    let list_name = opts["listName"].as_str().unwrap_or("");
    let words = words_from(pkg, &maps, decks.as_deref(), opts["keepProgress"] == true, chrono::Utc::now());
    if words.is_empty() {
        return json!({ "success": false, "error": "No words found in the chosen fields." });
    }
    let c = state.db.lock().unwrap();
    let run = || -> rusqlite::Result<(i64, i64, i64, i64)> {
        let tx = c.unchecked_transaction()?;
        let mut list_id = opts["listId"].as_i64().unwrap_or(0);
        if list_id == 0 || c.query_row("SELECT 1 FROM word_lists WHERE id = ?", [list_id], |_| Ok(())).optional()?.is_none() {
            const COLORS: [&str; 9] = ["#c8553d", "#d08a3a", "#c9a83b", "#5f9a5a", "#3f8f84", "#4f7fb0", "#6c6fc2", "#9467b8", "#b65f8f"];
            let n: i64 = c.query_row("SELECT COUNT(*) FROM word_lists", [], |r| r.get(0))?;
            let name: String = (if list_name.is_empty() { "Anki" } else { list_name }).chars().take(120).collect();
            c.execute("INSERT INTO word_lists (name, description, color) VALUES (?, 'Imported from Anki', ?)", params![name, COLORS[n as usize % COLORS.len()]])?;
            list_id = c.last_insert_rowid();
        }
        let (mut added, mut existing, mut progress) = (0, 0, 0);
        let today = db::today();
        for w in &words {
            let key = db::word_key(&w.word);
            let found: Option<(i64, Option<String>)> = c.query_row("SELECT id, sentence_context FROM words WHERE word_key(word) = ? LIMIT 1", [&key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let id = match found {
                Some((id, ctx)) => {
                    if !w.sentence.is_empty() && ctx.as_deref().unwrap_or("").is_empty() {
                        c.execute("UPDATE words SET sentence_context = ? WHERE id = ?", params![w.sentence, id])?;
                    }
                    existing += 1;
                    id
                }
                None => {
                    let src = if w.deck.is_empty() { "Anki".to_string() } else { format!("Anki: {}", w.deck) };
                    c.execute(
                        "INSERT INTO words (word, translation, source_language, target_language, sentence_context, pdf_name) VALUES (?, ?, ?, 'auto', ?, ?)",
                        params![w.word, w.translation, lang, w.sentence, src],
                    )?;
                    added += 1;
                    c.last_insert_rowid()
                }
            };
            c.execute("INSERT OR IGNORE INTO word_list_items (word_list_id, word_id) VALUES (?, ?)", [list_id, id])?;
            // Progress already made in the app is kept
            if c.query_row("SELECT 1 FROM word_familiarity WHERE word_lower = ?", [&key], |_| Ok(())).optional()?.is_none() {
                let s = w.srs.as_ref();
                c.execute(
                    "INSERT INTO word_familiarity (word_lower, familiarity_level, translation, easiness_factor, interval, repetitions, next_review_date, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)",
                    params![key, s.map(|s| s.level).unwrap_or(1), w.translation, s.map(|s| s.ef).unwrap_or(2.5), s.map(|s| s.interval).unwrap_or(0), s.map(|s| s.reps).unwrap_or(0), s.map(|s| s.next.clone()).unwrap_or_else(|| today.clone())],
                )?;
                if s.is_some() {
                    progress += 1;
                }
            }
        }
        tx.commit()?;
        Ok((added, existing, progress, list_id))
    };
    match run() {
        Ok((added, existing, progress, list_id)) => {
            drop(pending);
            *state.anki_pending.lock().unwrap() = None;
            json!({ "success": true, "added": added, "existing": existing, "progress": progress, "listId": list_id })
        }
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_guess() {
        assert_eq!(anki_text("<div>猫[ねこ]</div>[sound:a.mp3] &amp; {{c1::dog::hint}} &#x41;"), "猫 & dog A");
        assert_eq!(anki_text("<script>x</script>hi<br>there"), "hi there");
        let f = vec!["Front".to_string(), "Back".to_string(), "Example".to_string()];
        assert_eq!(guess_fields(&f, &[]), FieldMap { word: 0, translation: 1, sentence: 2 });
        assert_eq!(mark_word("The Cat sat", "cat"), "The <b>Cat</b> sat");
    }

    #[test]
    fn round_trip() {
        let rows = vec![
            json!({ "word": "kedi", "translation": "cat", "sentence_context": "Bir kedi.", "source_language": "tr", "pdf_name": "book.pdf", "interval": 10, "easiness_factor": 2.6, "repetitions": 3, "next_review_date": "2099-01-01" }),
            json!({ "word": "köpek", "translation": "dog", "source_language": "tr" }),
        ];
        let bytes = build_apkg("Turkish", &rows).unwrap();
        let pkg = read_apkg(&bytes).unwrap();
        assert_eq!(pkg.notes.len(), 2);
        assert_eq!(pkg.decks.iter().map(|d| d.1.as_str()).collect::<Vec<_>>(), vec!["Turkish"]);
        assert_eq!(pkg.note_types[0].2, vec!["Word", "Translation", "Sentence", "Source"]);
        let maps = HashMap::from([(MODEL_ID, FieldMap { word: 0, translation: 1, sentence: 2 })]);
        let words = words_from(&pkg, &maps, None, true, chrono::Utc::now());
        assert_eq!(words[0].word, "kedi");
        assert_eq!(words[0].sentence, "Bir kedi.");
        let p = words[0].srs.as_ref().unwrap();
        assert_eq!((p.interval, p.level), (10, 3));
        assert!(words[1].srs.is_none());
        assert_eq!(guid_for(&["a"]).len() > 5, true);
    }
}

#[cfg(test)]
mod parity {
    use super::*;
    /// Values from electron/anki.ts, so decks exported by either build match on re-import.
    #[test]
    fn matches_js() {
        assert_eq!(guid_for(&["linguareader", "kedi", "cat"]), "k)KdUQE6o8");
        assert_eq!(checksum("kedi"), 1174854684);
    }
}
