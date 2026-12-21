// Natural-sounding pronunciation, offline (port of electron/tts.ts). Nothing is
// bundled: the voice engine and each voice are downloaded when the user asks
// for them, into <data>/piper, the same folder the Electron app uses, so voices
// installed there keep working.
//
// The engine is sherpa-onnx 1.13.8 (Apache 2.0) from its npm builds; we use its
// C library. It runs in a separate process (worker.rs). Version 1.13, because
// 2.x dropped espeak-ng, which Piper voices need.

pub mod worker;

use crate::db::data_dir;
use crate::AppState;
use base64::Engine as _;
use md5::Md5;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::Response;
use tauri::{AppHandle, Emitter, Manager, State};

const ENGINE_VERSION: &str = "1.13.8";
/// npm package of the engine for each system, with its pinned SHA-512 (base64).
const ENGINES: &[(&str, &str, &str)] = &[
    ("windows-x86_64", "win-x64", "oZF1c9VPOKtMwn83Bboc5XSWL+76BRoyB3eUuVnCknBKxwSULZU2Foia9VHWzU+n4I12rPsP6z6H9Rp1hD9o8g=="),
    ("windows-aarch64", "win-arm64", "IfdKVT7tT5xAnlBqNkc70amt+bbn2Wkg0v3hwzKZIIyzlsWIUT0U1eQ+90pE8U4CR0SxVAN1kCmv7dmmQ4o0Qg=="),
    ("linux-x86_64", "linux-x64", "6plnhjagsSeTntCgnlag86hWbs/uZE9Crms1LgOb68/1nKsIQjMd+WG519m+aPwT6TrsBOiEMzrx41t8sL5L5g=="),
    ("linux-aarch64", "linux-arm64", "Tlg7a70b/Wge3OF8IgTHF9jhSVCsLyKQKhwc4BsJ5A+dL/SrFtGBjzuHp4XeLhiiOT7afCxX5PdSn/D4c8Lnuw=="),
    ("macos-x86_64", "darwin-x64", "7BLRpjM6w4f9W46/nmkmq8lEKUayhebvcpslCVQ+6QN2uReYlZEMDZlSpXMjme+hUFrPfRz8P3UNq8ep/4d19g=="),
    ("macos-aarch64", "darwin-arm64", "FPNgJMgnWVl/KhRTIhG3KL3A4Om63Rn4YKXc9/uHY7SzLcvqLJLc/h7UBWJwduXvv7K18t5NpxHR6XgXn4sjWw=="),
];
const MODELS: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/";
/// espeak-ng's pronunciation data, for Piper voices.
const ESPEAK: (&str, &str) = ("espeak-ng-data.tar.bz2", "4135ccf82e1f40613491c0874d4945ae9e9c7840933d8e25a6f9e003d9ebf533");
const ESPEAK_BYTES: u64 = 7252012;
const KOKORO: (&str, &str) = ("kokoro-int8-multi-lang-v1_0.tar.bz2", "72c347230107ef8a31098ec4d468a605244beef5f1ed00db97efa13518800653");
const KOKORO_BYTES: u64 = 132353410;
/// Voices catalog, pinned to a release of the voices repository.
const VOICES_BASE: &str = "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/";

/// Kokoro speakers we offer (sid = position in the model's speaker list).
const KOKORO_SPEAKERS: &[(&str, i32, &str, &str)] = &[
    ("en_US-kokoro_heart-high", 3, "Kokoro Heart", "United States"),
    ("en_US-kokoro_bella-high", 2, "Kokoro Bella", "United States"),
    ("en_US-kokoro_michael-high", 16, "Kokoro Michael", "United States"),
    ("en_GB-kokoro_emma-high", 21, "Kokoro Emma", "Great Britain"),
    ("en_GB-kokoro_george-high", 26, "Kokoro George", "Great Britain"),
    ("zh_CN-kokoro_xiaoxiao-high", 47, "Kokoro Xiaoxiao", "China"),
    ("zh_CN-kokoro_xiaoyi-high", 48, "Kokoro Xiaoyi", "China"),
    ("zh_CN-kokoro_yunxi-high", 50, "Kokoro Yunxi", "China"),
    ("zh_CN-kokoro_yunjian-high", 49, "Kokoro Yunjian", "China"),
];
fn is_kokoro(key: &str) -> bool {
    KOKORO_SPEAKERS.iter().any(|s| s.0 == key)
}

static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z]{2,3}_[A-Z]{2}-[A-Za-z0-9_]+-(x_low|low|medium|high)$").unwrap());
static FILE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z]{2,3}/[a-z]{2,3}_[A-Z]{2}/[A-Za-z0-9_]+/(x_low|low|medium|high)/[A-Za-z0-9_-]+\.onnx(\.json)?$").unwrap());
const MAX_TEXT: usize = 400;
/// The engine process is stopped after this long unused, to give its memory back.
const IDLE: Duration = Duration::from_secs(180);

const ENGINE_DIR: &str = "sherpa";
const ESPEAK_DIR: &str = "espeak-ng-data";
const VOICES_DIR: &str = "voices";
const KOKORO_DIR: &str = "kokoro";

fn root() -> PathBuf {
    data_dir().join("piper")
}
fn at(p: &str) -> PathBuf {
    root().join(p)
}
fn engine_entry() -> Option<&'static (&'static str, &'static str, &'static str)> {
    let k = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    ENGINES.iter().find(|e| e.0 == k)
}
fn supported() -> bool {
    engine_entry().is_some()
}
fn engine_installed() -> bool {
    at(ENGINE_DIR).join(worker::c_api_name()).exists() && at(ESPEAK_DIR).join("phontab").exists()
}
fn kokoro_installed() -> bool {
    at(KOKORO_DIR).join("model.int8.onnx").exists() && at(KOKORO_DIR).join("voices.bin").exists()
}
fn kokoro_chosen() -> Vec<String> {
    std::fs::read_to_string(at(KOKORO_DIR).join("chosen.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok())
        .map(|l| l.into_iter().filter_map(|v| v.as_str().map(String::from)).filter(|k| is_kokoro(k)).collect())
        .unwrap_or_default()
}
fn set_kokoro_chosen(keys: &[String]) {
    let mut seen = Vec::new();
    for k in keys {
        if !seen.contains(k) {
            seen.push(k.clone());
        }
    }
    let _ = std::fs::write(at(KOKORO_DIR).join("chosen.json"), serde_json::to_string(&seen).unwrap());
}

fn installed_voices() -> Vec<String> {
    let mut piper: Vec<String> = std::fs::read_dir(at(VOICES_DIR))
        .map(|d| {
            d.filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter_map(|f| f.strip_suffix(".onnx").map(String::from))
                .filter(|k| KEY.is_match(k) && at(VOICES_DIR).join(format!("{k}.onnx.json")).exists())
                .collect()
        })
        .unwrap_or_default();
    piper.sort();
    if kokoro_installed() {
        piper.extend(kokoro_chosen());
    }
    piper
}

// ---------------------------------------------------------------- worker process

struct Worker {
    child: Child,
    io: Option<(ChildStdin, ChildStdout)>,
}

pub struct Tts {
    worker: Mutex<Option<Worker>>,
    /// One request at a time; also held while the engine is (re)installed
    speaking: tokio::sync::Mutex<()>,
    installing: tokio::sync::Mutex<()>,
    last_used: Mutex<Instant>,
    cache: Mutex<Vec<(String, std::sync::Arc<Vec<u8>>)>>,
    catalog: Mutex<Option<(Instant, Vec<CatalogEntry>)>>,
}

impl Default for Tts {
    fn default() -> Self {
        Tts {
            worker: Mutex::new(None),
            speaking: tokio::sync::Mutex::new(()),
            installing: tokio::sync::Mutex::new(()),
            last_used: Mutex::new(Instant::now()),
            cache: Mutex::new(Vec::new()),
            catalog: Mutex::new(None),
        }
    }
}

impl Tts {
    fn stop_worker(&self) {
        if let Some(mut w) = self.worker.lock().unwrap().take() {
            let _ = w.child.kill();
            let _ = w.child.wait();
        }
    }

    fn take_io(&self) -> Result<(ChildStdin, ChildStdout), String> {
        let mut g = self.worker.lock().unwrap();
        if let Some(w) = g.as_mut() {
            if w.child.try_wait().ok().flatten().is_none() {
                if let Some(io) = w.io.take() {
                    return Ok(io);
                }
            }
            let _ = w.child.kill();
            let _ = w.child.wait();
            *g = None;
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        std::fs::create_dir_all(root()).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(exe);
        cmd.arg("--tts-worker").current_dir(root()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Windows also looks for the engine's DLLs on PATH; no console window
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut p = std::ffi::OsString::from(at(ENGINE_DIR));
            p.push(";");
            p.push(path);
            cmd.env("PATH", p).creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().map_err(|e| format!("The voice engine could not start ({e})"))?;
        let io = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        *g = Some(Worker { child, io: None });
        Ok(io)
    }

    fn give_back(&self, io: (ChildStdin, ChildStdout)) {
        if let Some(w) = self.worker.lock().unwrap().as_mut() {
            w.io = Some(io);
        }
    }
}

/// Stops the engine process when it has been idle for a while.
pub fn start_idle_timer(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let state = app.state::<AppState>();
            let tts = &state.tts;
            let Ok(_g) = tts.speaking.try_lock() else { continue };
            let idle = tts.last_used.lock().unwrap().elapsed() > IDLE;
            if idle && tts.worker.lock().unwrap().is_some() {
                tts.stop_worker();
            }
        }
    });
}

fn exchange(io: &mut (ChildStdin, ChildStdout), line: &str) -> Result<Result<Vec<u8>, String>, String> {
    let dead = |_| "The voice engine stopped.".to_string();
    io.0.write_all(line.as_bytes()).map_err(dead)?;
    io.0.write_all(b"\n").map_err(dead)?;
    io.0.flush().map_err(dead)?;
    let mut head = [0u8; 5];
    io.1.read_exact(&mut head).map_err(dead)?;
    let len = u32::from_le_bytes(head[1..5].try_into().unwrap()) as usize;
    let mut body = vec![0u8; len];
    io.1.read_exact(&mut body).map_err(dead)?;
    Ok(if head[0] == 1 { Ok(body) } else { Err(String::from_utf8_lossy(&body).into_owned()) })
}

// ---------------------------------------------------------------- downloads

enum Check {
    Sha512B64(&'static str),
    Sha256(&'static str),
    Md5(String),
}

/// Downloads to `file` (not memory), checking the hash on the way.
async fn download(http: &reqwest::Client, url: &str, file: &Path, check: Option<Check>, mut progress: impl FnMut(u64, u64)) -> Result<u64, String> {
    let mut res = http.get(url).timeout(Duration::from_secs(1800)).send().await.map_err(|e| format!("Download failed ({e})"))?;
    if !res.status().is_success() {
        return Err(format!("Download failed ({})", res.status().as_u16()));
    }
    let total = res.content_length().unwrap_or(0);
    let mut out = std::fs::File::create(file).map_err(|e| e.to_string())?;
    let (mut s512, mut s256, mut m5) = (Sha512::new(), Sha256::new(), Md5::new());
    let (mut got, mut last) = (0u64, 0u64);
    while let Some(chunk) = res.chunk().await.map_err(|e| format!("Download failed ({e})"))? {
        match check {
            Some(Check::Sha512B64(_)) => s512.update(&chunk),
            Some(Check::Sha256(_)) => s256.update(&chunk),
            Some(Check::Md5(_)) => m5.update(&chunk),
            None => {}
        }
        out.write_all(&chunk).map_err(|e| e.to_string())?;
        got += chunk.len() as u64;
        if got - last > 256 * 1024 || got == total {
            last = got;
            progress(got, total);
        }
    }
    let ok = match &check {
        Some(Check::Sha512B64(want)) => base64::engine::general_purpose::STANDARD.encode(s512.finalize()) == *want,
        Some(Check::Sha256(want)) => format!("{:x}", s256.finalize()) == *want,
        Some(Check::Md5(want)) => want.is_empty() || format!("{:x}", m5.finalize()) == *want,
        None => true,
    };
    if !ok {
        return Err("The download was damaged. Please try again.".into());
    }
    Ok(got)
}

/// Path inside `dir` for an archive entry, or None if it would land outside.
fn safe_join(dir: &Path, parts: &[String]) -> Option<PathBuf> {
    if parts.is_empty() || parts.iter().any(|p| p == ".." || p == "." || p.contains(':') || p.contains('\\')) {
        return None;
    }
    let mut out = dir.to_path_buf();
    for p in parts {
        out.push(p);
    }
    Some(out)
}

/// Unpacks regular files, folders and symlinks to a file next to them (the
/// engine's .so links), dropping `strip` leading folders, as electron/tar.ts.
fn untar(reader: impl Read, dir: &Path, strip: usize) -> std::io::Result<()> {
    let mut ar = tar::Archive::new(reader);
    let mut links = Vec::new();
    let name_ok = Regex::new(r"^[\w.+-]+$").unwrap();
    for entry in ar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.to_string_lossy().replace('\\', "/");
        let parts: Vec<String> = path.split('/').filter(|s| !s.is_empty()).map(String::from).collect();
        if parts.len() <= strip {
            continue;
        }
        let Some(target) = safe_join(dir, &parts[strip..]) else { continue };
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            std::fs::create_dir_all(&target)?;
        } else if kind.is_file() || kind == tar::EntryType::Continuous {
            if let Some(p) = target.parent() {
                std::fs::create_dir_all(p)?;
            }
            let mut f = std::fs::File::create(&target)?;
            std::io::copy(&mut entry, &mut f)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = entry.header().mode().unwrap_or(0o644);
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode((mode & 0o755) | 0o600))?;
            }
        } else if kind.is_symlink() {
            if let Some(to) = entry.link_name()?.map(|l| l.to_string_lossy().into_owned()) {
                if name_ok.is_match(&to) {
                    links.push((target, to));
                }
            }
        }
    }
    for (at, to) in links {
        let _ = std::fs::remove_file(&at);
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&to, &at).is_ok();
        #[cfg(not(unix))]
        let linked = false;
        if !linked {
            let src = at.parent().unwrap().join(&to);
            if src.exists() {
                std::fs::copy(src, &at)?;
            }
        }
    }
    Ok(())
}

/// Downloads an archive, checks it, and unpacks it into `dir`, replacing what was there.
async fn install_archive(http: &reqwest::Client, url: &str, check: Check, bz2: bool, dir: &str, strip: usize, progress: impl FnMut(u64, u64)) -> Result<(), String> {
    let stamp = chrono::Utc::now().timestamp_millis();
    let file = at(&format!("{dir}-{stamp}.download"));
    let tmp = at(&format!("{dir}-{stamp}.part"));
    let result = async {
        download(http, url, &file, Some(check), progress).await?;
        let (f2, t2) = (file.clone(), tmp.clone());
        tauri::async_runtime::spawn_blocking(move || -> std::io::Result<()> {
            let r = std::io::BufReader::new(std::fs::File::open(f2)?);
            std::fs::create_dir_all(&t2)?;
            if bz2 {
                untar(bzip2::read::BzDecoder::new(r), &t2, strip)
            } else {
                untar(flate2::read::GzDecoder::new(r), &t2, strip)
            }
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("Could not unpack the download ({e})"))?;
        let _ = std::fs::remove_dir_all(at(dir));
        std::fs::rename(&tmp, at(dir)).map_err(|e| e.to_string())
    }
    .await;
    let _ = std::fs::remove_file(&file);
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

async fn install_engine(tts: &Tts, http: &reqwest::Client, progress: &(impl Fn(u64, u64) + Sync)) -> Result<(), String> {
    let e = engine_entry().ok_or("Natural voices are not available on this system.")?;
    // The engine can't be replaced while it's loaded
    let _speaking = tts.speaking.lock().await;
    tts.stop_worker();
    std::fs::create_dir_all(root()).map_err(|e| e.to_string())?;
    if !at(ENGINE_DIR).join(worker::c_api_name()).exists() {
        let url = format!("https://registry.npmjs.org/sherpa-onnx-{0}/-/sherpa-onnx-{0}-{ENGINE_VERSION}.tgz", e.1);
        install_archive(http, &url, Check::Sha512B64(e.2), false, ENGINE_DIR, 1, |got, total| progress(got, total + ESPEAK_BYTES)).await?;
    }
    if !at(ESPEAK_DIR).join("phontab").exists() {
        install_archive(http, &format!("{MODELS}{}", ESPEAK.0), Check::Sha256(ESPEAK.1), true, ESPEAK_DIR, 1, |got, total| progress(got, total)).await?;
    }
    // The old Piper program (before sherpa-onnx) isn't used any more
    let _ = std::fs::remove_dir_all(at("engine"));
    Ok(())
}

// ---------------------------------------------------------------- catalog

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CatalogVoice {
    key: String,
    code: String,
    family: String,
    language: String,
    country: String,
    name: String,
    quality: String,
    size_bytes: u64,
}

#[derive(Clone)]
struct CatalogEntry {
    voice: CatalogVoice,
    files: Vec<(String, String, u64)>,
}

fn kokoro_entries() -> Vec<CatalogEntry> {
    KOKORO_SPEAKERS
        .iter()
        .map(|s| CatalogEntry {
            voice: CatalogVoice {
                key: s.0.into(),
                code: s.0.split('-').next().unwrap().into(),
                family: s.0[..2].into(),
                language: if s.0.starts_with("zh") { "Chinese" } else { "English" }.into(),
                country: s.3.into(),
                name: s.2.into(),
                quality: "high".into(),
                size_bytes: KOKORO_BYTES,
            },
            files: vec![],
        })
        .collect()
}

fn text80(v: &Value) -> String {
    v.as_str().map(|s| s.encode_utf16().take(80).collect::<Vec<_>>()).map(|u| String::from_utf16_lossy(&u)).unwrap_or_default()
}

fn parse_catalog(raw: &Value) -> Vec<CatalogEntry> {
    let mut voices = kokoro_entries();
    let Some(obj) = raw.as_object() else { return voices };
    for (key, v) in obj {
        if !KEY.is_match(key) || !v.is_object() {
            continue;
        }
        let files: Vec<(String, String, u64)> = v["files"]
            .as_object()
            .map(|f| {
                f.iter()
                    .filter(|(p, _)| FILE.is_match(p))
                    .map(|(p, f)| {
                        let md5 = match &f["md5_digest"] {
                            Value::Null => String::new(),
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        (p.clone(), md5, f["size_bytes"].as_f64().filter(|n| n.is_finite() && *n > 0.0).unwrap_or(0.0) as u64)
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !files.iter().any(|f| f.0.ends_with(".onnx")) || !files.iter().any(|f| f.0.ends_with(".onnx.json")) {
            continue;
        }
        let or = |s: String, d: String| if s.is_empty() { d } else { s };
        voices.push(CatalogEntry {
            voice: CatalogVoice {
                key: key.clone(),
                code: or(text80(&v["language"]["code"]), key.split('-').next().unwrap().into()),
                family: or(text80(&v["language"]["family"]), key[..2].into()),
                language: text80(&v["language"]["name_english"]),
                country: text80(&v["language"]["country_english"]),
                name: text80(&v["name"]),
                quality: text80(&v["quality"]),
                size_bytes: files.iter().map(|f| f.2).sum(),
            },
            files,
        });
    }
    voices
}

async fn load_catalog(tts: &Tts, http: &reqwest::Client) -> Result<Vec<CatalogEntry>, String> {
    if let Some((t, v)) = tts.catalog.lock().unwrap().as_ref() {
        if t.elapsed() < Duration::from_secs(6 * 3600) {
            return Ok(v.clone());
        }
    }
    let cache_file = at("voices.json");
    let fetched: Result<Value, String> = async {
        let res = http.get(format!("{VOICES_BASE}voices.json")).timeout(Duration::from_secs(60)).send().await.map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(res.status().as_u16().to_string());
        }
        res.json::<Value>().await.map_err(|e| e.to_string())
    }
    .await;
    let raw = match fetched {
        Ok(raw) => {
            let _ = std::fs::create_dir_all(root());
            let _ = std::fs::write(&cache_file, raw.to_string());
            raw
        }
        Err(err) => {
            // Offline: the last catalog we saw, if any
            let text = std::fs::read_to_string(&cache_file).map_err(|_| "Could not load the list of voices. Are you online?".to_string())?;
            log::warn!("[tts] using cached voice list: {err}");
            serde_json::from_str(&text).map_err(|e| e.to_string())?
        }
    };
    let voices = parse_catalog(&raw);
    *tts.catalog.lock().unwrap() = Some((Instant::now(), voices.clone()));
    Ok(voices)
}

/// Piper voices need a tokens file (phoneme → id), made from the voice's own settings.
fn write_tokens(key: &str) -> Result<(), String> {
    let file = at(VOICES_DIR).join(format!("{key}.tokens.txt"));
    if file.exists() {
        return Ok(());
    }
    let cfg: Value = std::fs::read_to_string(at(VOICES_DIR).join(format!("{key}.onnx.json")))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .ok_or("This voice has no phoneme table.")?;
    let map = cfg["phoneme_id_map"].as_object().ok_or("This voice has no phoneme table.")?;
    let mut out = String::new();
    for (sym, ids) in map {
        let first = ids.as_array().and_then(|a| a.first()).and_then(|v| v.as_f64()).filter(|n| n.fract() == 0.0);
        if let Some(id) = first {
            if !sym.contains(['\r', '\n']) {
                out.push_str(&format!("{sym} {}\n", id as i64));
            }
        }
    }
    std::fs::write(file, out).map_err(|e| e.to_string())
}

async fn install_voice(app: &AppHandle, tts: &Tts, http: &reqwest::Client, key: &str) -> Result<(), String> {
    let send = |stage: &str, got: u64, total: u64| {
        let _ = app.emit("tts-progress", serde_json::json!({ "key": key, "stage": stage, "got": got, "total": total }));
    };
    if !engine_installed() {
        install_engine(tts, http, &|got, total| send("engine", got, total)).await?;
    }
    if is_kokoro(key) {
        if !kokoro_installed() {
            install_archive(http, &format!("{MODELS}{}", KOKORO.0), Check::Sha256(KOKORO.1), true, KOKORO_DIR, 1, |got, total| send("voice", got, if total == 0 { KOKORO_BYTES } else { total })).await?;
        }
        let mut chosen = kokoro_chosen();
        chosen.push(key.to_string());
        set_kokoro_chosen(&chosen);
        return Ok(());
    }
    let entry = load_catalog(tts, http).await?.into_iter().find(|v| v.voice.key == key).ok_or("Unknown voice.")?;
    std::fs::create_dir_all(at(VOICES_DIR)).map_err(|e| e.to_string())?;
    let total: u64 = entry.files.iter().filter(|f| f.0.ends_with(".onnx") || f.0.ends_with(".onnx.json")).map(|f| f.2).sum();
    let mut done = 0u64;
    for (path, md5, _) in &entry.files {
        let suffix = if path.ends_with(".onnx.json") {
            ".onnx.json"
        } else if path.ends_with(".onnx") {
            ".onnx"
        } else {
            continue;
        };
        let url = format!("{VOICES_BASE}{}", path.split('/').map(|p| url::form_urlencoded::byte_serialize(p.as_bytes()).collect::<String>()).collect::<Vec<_>>().join("/"));
        // Written under the voice key (never a name from the catalog)
        let tmp = at(VOICES_DIR).join(format!("{key}{suffix}.part"));
        let got = match download(http, &url, &tmp, Some(Check::Md5(md5.clone())), |got, _| send("voice", done + got, total)).await {
            Ok(n) => n,
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(if e.starts_with("The download was damaged") { "The voice download was damaged. Please try again.".into() } else { e });
            }
        };
        done += got;
        std::fs::rename(&tmp, at(VOICES_DIR).join(format!("{key}{suffix}"))).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_file(at(VOICES_DIR).join(format!("{key}.tokens.txt")));
    write_tokens(key)
}

fn remove_voice(tts: &Tts, key: &str) {
    if is_kokoro(key) {
        let rest: Vec<String> = kokoro_chosen().into_iter().filter(|k| k != key).collect();
        if rest.is_empty() {
            // Last Kokoro voice: the shared model goes too
            tts.stop_worker();
            let _ = std::fs::remove_dir_all(at(KOKORO_DIR));
        } else {
            set_kokoro_chosen(&rest);
        }
        return;
    }
    for s in [".onnx", ".onnx.json", ".tokens.txt"] {
        let _ = std::fs::remove_file(at(VOICES_DIR).join(format!("{key}{s}")));
    }
}

// ---------------------------------------------------------------- speaking

fn voice_config(key: &str) -> Result<(worker::Voice, i32), String> {
    if let Some(k) = KOKORO_SPEAKERS.iter().find(|s| s.0 == key) {
        if !kokoro_installed() {
            return Err("This voice is not installed.".into());
        }
        let d = |f: &str| format!("{KOKORO_DIR}/{f}");
        let lexicons = if key.starts_with("en_GB") { ["lexicon-gb-en.txt", "lexicon-zh.txt"] } else { ["lexicon-us-en.txt", "lexicon-zh.txt"] };
        let fsts = if key.starts_with("zh") { ["date-zh.fst", "phone-zh.fst", "number-zh.fst"].map(d).join(",") } else { String::new() };
        return Ok((
            worker::Voice {
                kind: "kokoro".into(),
                model: d("model.int8.onnx"),
                voices: d("voices.bin"),
                tokens: d("tokens.txt"),
                data_dir: d("espeak-ng-data"),
                dict_dir: d("dict"),
                lexicon: lexicons.map(d).join(","),
                rule_fsts: fsts,
            },
            k.1,
        ));
    }
    if !at(VOICES_DIR).join(format!("{key}.onnx")).exists() {
        return Err("This voice is not installed.".into());
    }
    write_tokens(key)?;
    Ok((
        worker::Voice {
            kind: "vits".into(),
            model: format!("{VOICES_DIR}/{key}.onnx"),
            tokens: format!("{VOICES_DIR}/{key}.tokens.txt"),
            data_dir: ESPEAK_DIR.into(),
            voices: String::new(),
            dict_dir: String::new(),
            lexicon: String::new(),
            rule_fsts: String::new(),
        },
        0,
    ))
}

/// JS `text.replace(/\s+/g, ' ').trim()`.
fn squash(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c == '\u{feff}').filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The first `n` UTF-16 units, as JS `slice(0, n)` (without splitting a character).
fn first_units(s: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > n {
            return &s[..i];
        }
    }
    s
}

async fn synthesize(app: &AppHandle, key: &str, text: &str) -> Result<std::sync::Arc<Vec<u8>>, String> {
    let state = app.state::<AppState>();
    let tts = &state.tts;
    let cache_key = format!("{key}\n{text}");
    if let Some((_, hit)) = tts.cache.lock().unwrap().iter().find(|(k, _)| *k == cache_key) {
        return Ok(hit.clone());
    }
    // Voices installed before the engine changed: fetch the new engine once
    if !engine_installed() {
        let _g = tts.installing.lock().await;
        if !engine_installed() {
            install_engine(tts, &state.http, &|_, _| {}).await?;
        }
    }
    let (voice, sid) = voice_config(key)?;
    let line = serde_json::json!({
        "engine": ENGINE_DIR,
        "voice": {
            "kind": voice.kind, "model": voice.model, "tokens": voice.tokens, "dataDir": voice.data_dir,
            "voices": voice.voices, "dictDir": voice.dict_dir, "lexicon": voice.lexicon, "ruleFsts": voice.rule_fsts,
        },
        "text": squash(text),
        "sid": sid,
        "speed": 1.0,
    })
    .to_string();
    let _speaking = tts.speaking.lock().await;
    *tts.last_used.lock().unwrap() = Instant::now();
    let mut io = tts.take_io()?;
    let job = tauri::async_runtime::spawn_blocking(move || {
        let r = exchange(&mut io, &line);
        (io, r)
    });
    let out = match tokio::time::timeout(Duration::from_secs(30), job).await {
        Ok(Ok((io, Ok(r)))) => {
            tts.give_back(io);
            r
        }
        Ok(Ok((_, Err(e)))) => {
            tts.stop_worker();
            Err(e)
        }
        Ok(Err(e)) => {
            tts.stop_worker();
            Err(e.to_string())
        }
        Err(_) => {
            // Killing it ends the blocked read too
            tts.stop_worker();
            Err("The voice engine took too long.".into())
        }
    };
    *tts.last_used.lock().unwrap() = Instant::now();
    let wav = std::sync::Arc::new(out?);
    let mut cache = tts.cache.lock().unwrap();
    if cache.len() > 200 {
        cache.remove(0);
    }
    cache.push((cache_key, wav.clone()));
    Ok(wav)
}

// ---------------------------------------------------------------- commands

#[tauri::command]
pub fn tts_status() -> Value {
    serde_json::json!({ "supported": supported(), "engine": engine_installed(), "voices": installed_voices() })
}

#[tauri::command]
pub async fn tts_catalog(state: State<'_, AppState>) -> Result<Vec<CatalogVoice>, String> {
    if !supported() {
        return Ok(vec![]);
    }
    Ok(load_catalog(&state.tts, &state.http).await?.into_iter().map(|e| e.voice).collect())
}

#[tauri::command]
pub async fn tts_install(app: AppHandle, state: State<'_, AppState>, key: String) -> Result<Vec<String>, String> {
    if !KEY.is_match(&key) {
        return Err("Invalid voice".into());
    }
    if !supported() {
        return Err("Natural voices are not available on this system.".into());
    }
    // One download at a time; a second click on the same voice waits for the first
    let _g = state.tts.installing.lock().await;
    if !installed_voices().contains(&key) || !engine_installed() {
        install_voice(&app, &state.tts, &state.http, &key).await?;
    }
    Ok(installed_voices())
}

#[tauri::command]
pub fn tts_remove(state: State<'_, AppState>, key: String) -> Vec<String> {
    if !KEY.is_match(&key) {
        return installed_voices();
    }
    remove_voice(&state.tts, &key);
    state.tts.cache.lock().unwrap().retain(|(k, _)| !k.starts_with(&format!("{key}\n")));
    installed_voices()
}

#[tauri::command]
pub async fn tts_speak(app: AppHandle, key: String, text: String) -> Result<Response, String> {
    if !KEY.is_match(&key) || text.trim().is_empty() {
        return Err("Invalid request".into());
    }
    let wav = synthesize(&app, &key, first_units(&text, MAX_TEXT)).await?;
    Ok(Response::new(wav.as_ref().clone()))
}

/// Stops the engine process when the app quits.
pub fn shutdown(app: &AppHandle) {
    app.state::<AppState>().tts.stop_worker();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_helpers() {
        assert_eq!(squash("  a\n\tb\u{feff} c  "), "a b c");
        assert_eq!(first_units("ab😀c", 3), "ab");
        assert_eq!(first_units("ab😀c", 4), "ab😀");
    }

    #[test]
    fn catalog_filters() {
        let raw = serde_json::json!({
            "fr_FR-siwis-medium": {
                "name": "siwis", "quality": "medium",
                "language": { "code": "fr_FR", "family": "fr", "name_english": "French", "country_english": "France" },
                "files": {
                    "fr/fr_FR/siwis/medium/fr_FR-siwis-medium.onnx": { "size_bytes": 100, "md5_digest": "x" },
                    "fr/fr_FR/siwis/medium/fr_FR-siwis-medium.onnx.json": { "size_bytes": 5, "md5_digest": "y" },
                    "fr/fr_FR/siwis/medium/MODEL_CARD": { "size_bytes": 1 }
                }
            },
            "../evil-x-low": { "files": {} },
            "de_DE-nofiles-low": { "files": { "../../x.onnx": { "size_bytes": 1 } } }
        });
        let v = parse_catalog(&raw);
        assert_eq!(v.len(), KOKORO_SPEAKERS.len() + 1);
        let fr = v.last().unwrap();
        assert_eq!(fr.voice.size_bytes, 105);
        assert_eq!(fr.files.len(), 2);
        assert_eq!(fr.voice.language, "French");
    }

    #[test]
    fn untar_refuses_escapes() {
        let mut b = tar::Builder::new(Vec::new());
        for (name, body) in [("package/ok.txt", "ok"), ("package/sub/deep.txt", "deep")] {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, name, body.as_bytes()).unwrap();
        }
        // A raw "../" name (the builder refuses to write one, so patch the header)
        let mut h = tar::Header::new_gnu();
        h.as_old_mut().name[..15].copy_from_slice(b"package/../x.tx");
        h.set_size(1);
        h.set_cksum();
        b.append(&h, &b"x"[..]).unwrap();
        let data = b.into_inner().unwrap();
        let dir = std::env::temp_dir().join(format!("lr-untar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        untar(&data[..], &dir, 1).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("ok.txt")).unwrap(), "ok");
        assert_eq!(std::fs::read_to_string(dir.join("sub/deep.txt")).unwrap(), "deep");
        assert!(!dir.parent().unwrap().join("x.tx").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// End to end against the real engine (downloads prepared by hand, see the PR):
    /// XDG_CONFIG_HOME=<tmp> TTS_E2E=<dir with engine.tgz, espeak.tar.bz2, voice.tar.bz2>
    /// TTS_WORKER_BIN=target/debug/linguareader cargo test speaks_e2e -- --ignored
    #[test]
    #[ignore]
    fn speaks_e2e() {
        let src = PathBuf::from(std::env::var("TTS_E2E").unwrap());
        let open = |f: &str| std::io::BufReader::new(std::fs::File::open(src.join(f)).unwrap());
        std::fs::create_dir_all(root()).unwrap();
        untar(flate2::read::GzDecoder::new(open("engine.tgz")), &at(ENGINE_DIR), 1).unwrap();
        untar(bzip2::read::BzDecoder::new(open("espeak.tar.bz2")), &at(ESPEAK_DIR), 1).unwrap();
        let tmp = root().join("voice-tmp");
        untar(bzip2::read::BzDecoder::new(open("voice.tar.bz2")), &tmp, 1).unwrap();
        std::fs::create_dir_all(at(VOICES_DIR)).unwrap();
        let key = "en_US-lessac-low";
        for s in [".onnx", ".onnx.json"] {
            std::fs::copy(tmp.join(format!("{key}{s}")), at(VOICES_DIR).join(format!("{key}{s}"))).unwrap();
        }
        assert!(engine_installed());
        assert_eq!(installed_voices(), vec![key.to_string()]);
        let (voice, sid) = voice_config(key).unwrap();
        let line = serde_json::json!({
            "engine": ENGINE_DIR,
            "voice": { "kind": voice.kind, "model": voice.model, "tokens": voice.tokens, "dataDir": voice.data_dir },
            "text": squash("Hello there.  This is a test of the voice engine."), "sid": sid, "speed": 1.0,
        })
        .to_string();
        let mut child = Command::new(std::env::var("TTS_WORKER_BIN").unwrap())
            .arg("--tts-worker")
            .current_dir(root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut io = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let wav = exchange(&mut io, &line).unwrap().unwrap();
        // A second request reuses the loaded voice. VITS samples noise, so the
        // audio differs a little each time; compare rate and length only.
        let again = exchange(&mut io, &line).unwrap().unwrap();
        assert_eq!(wav[24..28], again[24..28]);
        assert!((wav.len() as f64 / again.len() as f64 - 1.0).abs() < 0.2);
        let bad = exchange(&mut io, r#"{"engine":"sherpa","voice":{"kind":"vits","model":"voices/missing.onnx","tokens":"x","dataDir":"x"},"text":"hi","sid":0,"speed":1}"#).unwrap();
        assert!(bad.is_err());
        drop(io);
        child.wait().unwrap();
        std::fs::write(root().join("rust.wav"), &wav).unwrap();
        assert!(wav.len() > 44 + 16000);
    }
}
