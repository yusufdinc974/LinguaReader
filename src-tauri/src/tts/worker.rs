// The voice engine runs here, in a process of its own (this same program
// started with `--tts-worker`), as in the Electron app:
// - the engine brings its own ONNX Runtime, which must not meet the one OCR
//   loads in the main process;
// - a crash in the engine can't take the app down;
// - its memory goes away when it is stopped after a few idle minutes.
//
// Requests come in on stdin, one JSON object per line. Each answer is a status
// byte (1 ok, 0 error), a little-endian u32 length and the bytes (a WAV file or
// an error message). Paths are relative to the voices folder, which is this
// process's working directory: the engine can't open non-ASCII paths on Windows.

use serde::Deserialize;
use std::ffi::{c_char, c_float, c_void, CString};
use std::io::{BufRead, Write};
use std::ptr;

#[repr(C)]
struct Vits {
    model: *const c_char,
    lexicon: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    noise_scale: c_float,
    noise_scale_w: c_float,
    length_scale: c_float,
    dict_dir: *const c_char,
}

#[repr(C)]
struct Matcha {
    acoustic_model: *const c_char,
    vocoder: *const c_char,
    lexicon: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    noise_scale: c_float,
    length_scale: c_float,
    dict_dir: *const c_char,
}

#[repr(C)]
struct Kokoro {
    model: *const c_char,
    voices: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    length_scale: c_float,
    dict_dir: *const c_char,
    lexicon: *const c_char,
    lang: *const c_char,
}

#[repr(C)]
struct Kitten {
    model: *const c_char,
    voices: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    length_scale: c_float,
}

#[repr(C)]
struct Zipvoice {
    tokens: *const c_char,
    encoder: *const c_char,
    decoder: *const c_char,
    vocoder: *const c_char,
    data_dir: *const c_char,
    lexicon: *const c_char,
    feat_scale: c_float,
    t_shift: c_float,
    target_rms: c_float,
    guidance_scale: c_float,
}

#[repr(C)]
struct Pocket {
    lm_flow: *const c_char,
    lm_main: *const c_char,
    encoder: *const c_char,
    decoder: *const c_char,
    text_conditioner: *const c_char,
    vocab_json: *const c_char,
    token_scores_json: *const c_char,
    voice_embedding_cache_capacity: i32,
}

#[repr(C)]
struct Supertonic {
    duration_predictor: *const c_char,
    text_encoder: *const c_char,
    vector_estimator: *const c_char,
    vocoder: *const c_char,
    tts_json: *const c_char,
    unicode_indexer: *const c_char,
    voice_style: *const c_char,
}

#[repr(C)]
struct ModelConfig {
    vits: Vits,
    num_threads: i32,
    debug: i32,
    provider: *const c_char,
    matcha: Matcha,
    kokoro: Kokoro,
    kitten: Kitten,
    zipvoice: Zipvoice,
    pocket: Pocket,
    supertonic: Supertonic,
}

/// `SherpaOnnxOfflineTtsConfig` of sherpa-onnx 1.13.8 (c-api.h). Zeroed fields
/// take the engine's defaults, as they do through its Node addon.
#[repr(C)]
struct TtsConfig {
    model: ModelConfig,
    rule_fsts: *const c_char,
    max_num_sentences: i32,
    rule_fars: *const c_char,
    silence_scale: c_float,
}

#[repr(C)]
struct GeneratedAudio {
    samples: *const c_float,
    n: i32,
    sample_rate: i32,
}

type Create = unsafe extern "C" fn(*const TtsConfig) -> *const c_void;
type Destroy = unsafe extern "C" fn(*const c_void);
type Generate = unsafe extern "C" fn(*const c_void, *const c_char, i32, c_float) -> *const GeneratedAudio;
type DestroyAudio = unsafe extern "C" fn(*const GeneratedAudio);

/// What the main process asks for. Empty strings are left unset.
#[derive(Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Voice {
    pub kind: String,
    pub model: String,
    pub tokens: String,
    pub data_dir: String,
    #[serde(default)]
    pub voices: String,
    #[serde(default)]
    pub dict_dir: String,
    #[serde(default)]
    pub lexicon: String,
    #[serde(default)]
    pub rule_fsts: String,
}

#[derive(Deserialize)]
struct Request {
    engine: String,
    voice: Voice,
    text: String,
    sid: i32,
    speed: f32,
}

struct Engine {
    _lib: libloading::Library,
    create: Create,
    destroy: Destroy,
    generate: Generate,
    destroy_audio: DestroyAudio,
}

#[cfg(windows)]
const C_API: &str = "sherpa-onnx-c-api.dll";
#[cfg(target_os = "macos")]
const C_API: &str = "libsherpa-onnx-c-api.dylib";
#[cfg(all(unix, not(target_os = "macos")))]
const C_API: &str = "libsherpa-onnx-c-api.so";

pub fn c_api_name() -> &'static str {
    C_API
}

fn load(engine: &str) -> Result<Engine, String> {
    let file = std::path::Path::new(engine).join(C_API);
    let file = std::fs::canonicalize(&file).map_err(|e| format!("The voice engine is missing ({e})"))?;
    // SAFETY: a library we downloaded and checked (SHA-512) ourselves.
    unsafe {
        #[cfg(windows)]
        let lib: libloading::Library = {
            // Look for its onnxruntime.dll next to it, not in the app folder
            const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x8;
            libloading::os::windows::Library::load_with_flags(&file, LOAD_WITH_ALTERED_SEARCH_PATH).map_err(|e| e.to_string())?.into()
        };
        #[cfg(not(windows))]
        let lib = libloading::Library::new(&file).map_err(|e| e.to_string())?;
        let create = *lib.get::<Create>(b"SherpaOnnxCreateOfflineTts\0").map_err(|e| e.to_string())?;
        let destroy = *lib.get::<Destroy>(b"SherpaOnnxDestroyOfflineTts\0").map_err(|e| e.to_string())?;
        let generate = *lib.get::<Generate>(b"SherpaOnnxOfflineTtsGenerate\0").map_err(|e| e.to_string())?;
        let destroy_audio = *lib.get::<DestroyAudio>(b"SherpaOnnxDestroyOfflineTtsGeneratedAudio\0").map_err(|e| e.to_string())?;
        Ok(Engine { _lib: lib, create, destroy, generate, destroy_audio })
    }
}

fn cstr(s: &str, keep: &mut Vec<CString>) -> *const c_char {
    if s.is_empty() {
        return ptr::null();
    }
    let c = CString::new(s.replace('\0', "")).unwrap_or_default();
    let p = c.as_ptr();
    keep.push(c);
    p
}

fn create(e: &Engine, v: &Voice) -> Result<*const c_void, String> {
    let mut keep = Vec::new();
    // SAFETY: every field is a pointer, int or float; all-zero is the C API's "unset".
    let mut cfg: TtsConfig = unsafe { std::mem::zeroed() };
    cfg.model.num_threads = 2;
    cfg.model.provider = cstr("cpu", &mut keep);
    cfg.max_num_sentences = 1;
    cfg.rule_fsts = cstr(&v.rule_fsts, &mut keep);
    match v.kind.as_str() {
        "kokoro" => {
            let k = &mut cfg.model.kokoro;
            k.model = cstr(&v.model, &mut keep);
            k.voices = cstr(&v.voices, &mut keep);
            k.tokens = cstr(&v.tokens, &mut keep);
            k.data_dir = cstr(&v.data_dir, &mut keep);
            k.dict_dir = cstr(&v.dict_dir, &mut keep);
            k.lexicon = cstr(&v.lexicon, &mut keep);
        }
        _ => {
            let k = &mut cfg.model.vits;
            k.model = cstr(&v.model, &mut keep);
            k.tokens = cstr(&v.tokens, &mut keep);
            k.data_dir = cstr(&v.data_dir, &mut keep);
        }
    }
    // SAFETY: cfg and the strings it points to live until the call returns.
    let tts = unsafe { (e.create)(&cfg) };
    if tts.is_null() {
        return Err("The voice could not be loaded.".into());
    }
    Ok(tts)
}

/// Float samples → a 16-bit mono WAV file the page can play.
pub fn wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        // Math.round, as in the Electron worker
        let v = (s.clamp(-1.0, 1.0) as f64 * 32767.0 + 0.5).floor() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Entry point of the worker process.
pub fn main() {
    let mut engine: Option<Engine> = None;
    // The last few voices stay loaded
    let mut loaded: Vec<(Voice, *const c_void)> = Vec::new();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let result = (|| -> Result<Vec<u8>, String> {
            let req: Request = serde_json::from_str(&line).map_err(|e| e.to_string())?;
            if engine.is_none() {
                engine = Some(load(&req.engine)?);
            }
            let e = engine.as_ref().unwrap();
            let tts = match loaded.iter().find(|(v, _)| *v == req.voice) {
                Some((_, t)) => *t,
                None => {
                    let t = create(e, &req.voice)?;
                    if loaded.len() >= 3 {
                        let (_, old) = loaded.remove(0);
                        // SAFETY: made by create() and no longer used
                        unsafe { (e.destroy)(old) };
                    }
                    loaded.push((req.voice.clone(), t));
                    t
                }
            };
            let text = CString::new(req.text.replace('\0', "")).unwrap_or_default();
            // SAFETY: tts is live; the result is freed below.
            let audio = unsafe { (e.generate)(tts, text.as_ptr(), req.sid, req.speed) };
            if audio.is_null() {
                return Err("The voice engine made no sound.".into());
            }
            // SAFETY: n samples at `samples`, valid until destroy_audio.
            let out = unsafe {
                let a = &*audio;
                let wav = if a.n > 0 && !a.samples.is_null() {
                    Some(wav(std::slice::from_raw_parts(a.samples, a.n as usize), a.sample_rate.max(1) as u32))
                } else {
                    None
                };
                (e.destroy_audio)(audio);
                wav
            };
            out.ok_or_else(|| "The voice engine made no sound.".to_string())
        })();
        let (status, body) = match result {
            Ok(b) => (1u8, b),
            Err(msg) => (0u8, msg.into_bytes()),
        };
        let ok = stdout.write_all(&[status]).and_then(|_| stdout.write_all(&(body.len() as u32).to_le_bytes())).and_then(|_| stdout.write_all(&body)).and_then(|_| stdout.flush());
        if ok.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_and_rounding() {
        let w = wav(&[0.0, 1.0, -1.0, 0.5, 2.0], 22050);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 22050);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 10);
        let s: Vec<i16> = w[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        // Math.round(0.5 * 32767) = 16384, Math.round(-32767) = -32767
        assert_eq!(s, vec![0, 32767, -32767, 16384, 32767]);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn struct_sizes_match_c() {
        // 64-bit layout of c-api.h 1.13.8, worked out by hand
        assert_eq!(std::mem::size_of::<Vits>(), 8 * 4 + 4 * 3 + 4 + 8);
        assert_eq!(std::mem::size_of::<Kokoro>(), 8 * 4 + 8 + 8 * 3);
        // From gcc with sherpa-onnx's c-api.h (x86-64 Linux)
        assert_eq!(std::mem::size_of::<TtsConfig>(), 448);
        assert_eq!(std::mem::offset_of!(TtsConfig, rule_fsts), 416);
        assert_eq!(std::mem::offset_of!(TtsConfig, max_num_sentences), 424);
        assert_eq!(std::mem::offset_of!(TtsConfig, silence_scale), 440);
        assert_eq!(std::mem::offset_of!(ModelConfig, kokoro), 128);
        assert_eq!(std::mem::offset_of!(ModelConfig, provider), 64);
        assert_eq!(std::mem::size_of::<GeneratedAudio>(), 16);
    }
}
