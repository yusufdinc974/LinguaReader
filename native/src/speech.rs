// Reading aloud, as src/lib/speech.ts does it: a downloaded natural voice
// (Piper/Kokoro, made by the shared tts module) or one of the computer's own
// voices. Natural voices come back as WAV and play through rodio.

use crate::{bg, lang};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};

/// One of the computer's voices.
#[derive(Clone)]
pub struct SystemVoice {
    pub id: String,
    pub name: String,
    pub lang: String,
}

#[derive(Clone)]
pub enum Voice {
    System(SystemVoice),
    Piper(String),
}

pub enum Outcome {
    Ok,
    NoLang,
    NoVoice(String),
    Failed(String),
}

// ---------------------------------------------------------------- settings

fn setting(key: &str) -> Option<String> {
    bg::state().db.lock().ok().and_then(|c| crate::db::setting(&c, key)).filter(|s| !s.is_empty())
}

fn set_setting(key: &str, v: &str) {
    if let Ok(c) = bg::state().db.lock() {
        let _ = crate::db::set_setting(&c, key, v);
    }
}

/// Saved choice per language: "system:<id>" or "piper:<key>".
pub fn voice_pref(lang: &str) -> String {
    setting(&format!("native_voice:{lang}")).unwrap_or_default()
}

pub fn set_voice_pref(lang: &str, v: &str) {
    set_setting(&format!("native_voice:{lang}"), v);
}

pub fn set_learn_lang(l: &str) {
    set_setting("native_learn_lang", l);
}

// ---------------------------------------------------------------- natural voices

static PIPER: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// Installed natural voices (cached; `set_piper` after changes).
pub fn piper_voices() -> Vec<String> {
    let mut p = PIPER.lock().unwrap();
    if p.is_none() {
        let s = crate::tts::tts_status();
        *p = Some(s["voices"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default());
    }
    p.clone().unwrap_or_default()
}

pub fn set_piper(keys: Vec<String>) {
    *PIPER.lock().unwrap() = Some(keys);
}

pub fn piper_family(key: &str) -> &str {
    key.split(['_', '-']).next().unwrap_or("")
}

/// "zh_CN-kokoro_xiaoxiao-high" → "Kokoro Xiaoxiao (zh-CN)", "fr_FR-siwis-medium" → "siwis (fr-FR)".
pub fn voice_label(k: &str) -> String {
    let mut parts = k.split('-');
    let code = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    let pretty = match name.strip_prefix("kokoro_") {
        Some(n) => {
            let mut c = n.chars();
            format!("Kokoro {}{}", c.next().map(|f| f.to_uppercase().to_string()).unwrap_or_default(), c.as_str())
        }
        None => name.to_string(),
    };
    format!("{pretty} ({})", code.replace('_', "-"))
}

// ---------------------------------------------------------------- system voices

enum SysCmd {
    Speak { id: String, lang: String, text: String, rate: f32 },
    Stop,
}

struct System {
    tx: Sender<SysCmd>,
    voices: Arc<Mutex<Vec<SystemVoice>>>,
}

fn system() -> &'static System {
    static S: OnceLock<System> = OnceLock::new();
    S.get_or_init(|| {
        let (tx, rx) = channel::<SysCmd>();
        let voices = Arc::new(Mutex::new(Vec::new()));
        let v2 = voices.clone();
        // The speech engine stays on one thread
        std::thread::Builder::new()
            .name("speech".into())
            .spawn(move || system_thread(rx, v2))
            .ok();
        System { tx, voices }
    })
}

#[cfg(any(windows, target_os = "macos"))]
fn system_thread(rx: std::sync::mpsc::Receiver<SysCmd>, voices: Arc<Mutex<Vec<SystemVoice>>>) {
    let mut engine = match tts::Tts::default() {
        Ok(t) => t,
        Err(e) => {
            log::warn!("No system speech: {e}");
            return;
        }
    };
    let all = engine.voices().unwrap_or_default();
    *voices.lock().unwrap() = all.iter().map(|v| SystemVoice { id: v.id(), name: v.name(), lang: v.language().to_string() }).collect();
    bg::repaint();
    while let Ok(cmd) = rx.recv() {
        match cmd {
            SysCmd::Stop => {
                let _ = engine.stop();
            }
            SysCmd::Speak { id, text, rate, .. } => {
                if let Some(v) = all.iter().find(|v| v.id() == id) {
                    let _ = engine.set_voice(v);
                }
                // Web Speech's 0.9 is a little slower than normal
                let r = engine.normal_rate() * rate;
                let _ = engine.set_rate(r.clamp(engine.min_rate(), engine.max_rate()));
                if let Err(e) = engine.speak(text, true) {
                    log::warn!("Speaking failed: {e}");
                }
            }
        }
    }
}

/// Linux: speech-dispatcher's command line, if it's there.
#[cfg(not(any(windows, target_os = "macos")))]
fn system_thread(rx: std::sync::mpsc::Receiver<SysCmd>, voices: Arc<Mutex<Vec<SystemVoice>>>) {
    let langs: Vec<String> = std::process::Command::new("spd-say")
        .arg("-L")
        .output()
        .ok()
        .map(|o| {
            let mut l: Vec<String> = String::from_utf8_lossy(&o.stdout)
                .lines()
                .skip(1)
                .filter_map(|line| line.split_whitespace().nth(1).map(String::from))
                .collect();
            l.sort();
            l.dedup();
            l
        })
        .unwrap_or_default();
    *voices.lock().unwrap() = langs
        .into_iter()
        .filter_map(|l| lang::family(&l).map(|f| f.to_string()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|f| SystemVoice { id: format!("spd:{f}"), name: format!("speech-dispatcher ({f})"), lang: f })
        .collect();
    bg::repaint();
    while let Ok(cmd) = rx.recv() {
        match cmd {
            SysCmd::Stop => {
                let _ = std::process::Command::new("spd-say").arg("-S").status();
            }
            SysCmd::Speak { lang, text, rate, .. } => {
                let r = ((rate - 1.0) * 100.0) as i32;
                let _ = std::process::Command::new("spd-say").args(["-l", &lang, "-r", &r.to_string(), "--", &text]).spawn();
            }
        }
    }
}

pub fn system_voices(lang_family: Option<&str>) -> Vec<SystemVoice> {
    let all = system().voices.lock().unwrap().clone();
    match lang_family {
        Some(f) => all.into_iter().filter(|v| lang::family(&v.lang).map(|x| x.eq_ignore_ascii_case(f)).unwrap_or(false)).collect(),
        None => all,
    }
}

/// The voice that will read `lang`: the user's choice, else a natural voice, else the best system one.
pub fn pick_voice(lang: &str) -> Option<Voice> {
    let piper: Vec<String> = piper_voices().into_iter().filter(|k| piper_family(k) == lang).collect();
    let sys = system_voices(Some(lang));
    let pref = voice_pref(lang);
    if let Some(k) = pref.strip_prefix("piper:") {
        if piper.iter().any(|p| p == k) {
            return Some(Voice::Piper(k.to_string()));
        }
    }
    if let Some(id) = pref.strip_prefix("system:") {
        if let Some(v) = sys.iter().find(|v| v.id == id) {
            return Some(Voice::System(v.clone()));
        }
    }
    if let Some(k) = piper.first() {
        return Some(Voice::Piper(k.clone()));
    }
    let score = |v: &SystemVoice| {
        let n = v.name.to_lowercase();
        if ["natural", "neural", "premium", "enhanced"].iter().any(|w| n.contains(w)) {
            4
        } else {
            0
        }
    };
    sys.into_iter().max_by_key(score).map(Voice::System)
}

// ---------------------------------------------------------------- playing

static PLAYING: Mutex<Option<Arc<rodio::Player>>> = Mutex::new(None);

pub fn stop() {
    let _ = system().tx.send(SysCmd::Stop);
    if let Some(p) = PLAYING.lock().unwrap().take() {
        p.stop();
    }
}

/// A 16-bit PCM WAV (what the tts module writes) → channels, rate, samples.
fn parse_wav(b: &[u8]) -> Option<(u16, u32, Vec<f32>)> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let (mut i, mut fmt) = (12, None);
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().ok()?) as usize;
        let body = &b[i + 8..(i + 8 + len).min(b.len())];
        if id == b"fmt " && body.len() >= 16 {
            let ch = u16::from_le_bytes([body[2], body[3]]);
            let rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            fmt = Some((ch, rate, bits));
        } else if id == b"data" {
            let (ch, rate, bits) = fmt?;
            if bits != 16 {
                return None;
            }
            let s = body.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
            return Some((ch, rate, s));
        }
        i += 8 + len + (len & 1);
    }
    None
}

fn play_wav(bytes: Vec<u8>, rate: f32) -> Result<(), String> {
    let (ch, sr, samples) = parse_wav(&bytes).ok_or("Unreadable audio")?;
    // Like the web build: playback a little faster than `rate`, within 0.7–1.2
    let speed = (rate + 0.1).clamp(0.7, 1.2);
    let sr = ((sr as f32) * speed) as u32;
    let ch = std::num::NonZero::new(ch.max(1)).unwrap();
    let srn = std::num::NonZero::new(sr.max(1)).ok_or("bad rate")?;
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            // The audio device is opened for each sound and closed after it
            let Ok(sink) = rodio::DeviceSinkBuilder::open_default_sink() else { return };
            let player = Arc::new(rodio::Player::connect_new(sink.mixer()));
            player.append(rodio::buffer::SamplesBuffer::new(ch, srn, samples));
            *PLAYING.lock().unwrap() = Some(player.clone());
            player.sleep_until_end();
            let mut p = PLAYING.lock().unwrap();
            if p.as_ref().map(|x| Arc::ptr_eq(x, &player)).unwrap_or(false) {
                *p = None;
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Reads `text` aloud in `lang` (a family code like "fr"). Runs in the background;
/// the outcome arrives under `key` as {ok, reason, lang, message}.
pub fn speak(key: &str, text: &str, lang: Option<String>, rate: f32) {
    let t = text.trim().to_string();
    let key = key.to_string();
    let Some(lang) = lang else {
        bg::run(&key, async { Ok(serde_json::json!({ "ok": false, "reason": "no-lang" })) });
        return;
    };
    let voice = pick_voice(&lang);
    stop();
    bg::run(&key, async move {
        let fail = |m: String| Ok(serde_json::json!({ "ok": false, "reason": "failed", "lang": lang, "message": m }));
        match voice {
            None => Ok(serde_json::json!({ "ok": false, "reason": "no-voice", "lang": lang })),
            Some(Voice::System(v)) => {
                let _ = system().tx.send(SysCmd::Speak { id: v.id, lang: lang.clone(), text: t, rate });
                Ok(serde_json::json!({ "ok": true }))
            }
            Some(Voice::Piper(k)) => match crate::tts::tts_speak(bg::app(), k, t).await {
                Ok(resp) => match play_wav(resp.0, rate) {
                    Ok(()) => Ok(serde_json::json!({ "ok": true })),
                    Err(e) => fail(e),
                },
                Err(e) => fail(e),
            },
        }
    });
}

/// Turns a speak result into the hint the web interface shows, if any.
pub fn outcome(v: &serde_json::Value) -> Outcome {
    if v["ok"] == true {
        return Outcome::Ok;
    }
    match v["reason"].as_str() {
        Some("no-lang") => Outcome::NoLang,
        Some("no-voice") => Outcome::NoVoice(v["lang"].as_str().unwrap_or("").to_string()),
        _ => Outcome::Failed(v["message"].as_str().unwrap_or("").to_string()),
    }
}

/// Starts the system voice engine early, so its voice list is ready.
pub fn warm_up() {
    let _ = system();
}
