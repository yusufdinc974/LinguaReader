// Text recognition is an optional download: the models (PaddleOCR, Apache-2.0)
// and the ONNX Runtime library are fetched when the user first needs them,
// instead of making every install ~130 MB bigger. Everything is checked
// against a SHA-256 pinned here, written to a temporary folder, and only then
// moved into <data>/ocr-models.

use crate::db::data_dir;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

/// Same files, several hosts (as scripts/fetch-ocr-models.mjs).
const MIRRORS: &[&str] = &[
    "https://huggingface.co/snowfluke/ppu-paddle-ocr-models/resolve/main",
    "https://media.githubusercontent.com/media/PT-Perkasa-Pilar-Utama/ppu-paddle-ocr-models/main",
    "https://raw.githubusercontent.com/PT-Perkasa-Pilar-Utama/ppu-paddle-ocr-models/main",
];

/// Local name, remote path, SHA-256, size.
const MODELS: &[(&str, &str, &str, u64)] = &[
    ("det.onnx", "detection/PP-OCRv6_small_det.onnx", "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e", 9880512),
    ("rec-v6.onnx", "recognition/PP-OCRv6_small_rec.onnx", "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634", 21159378),
    ("rec-v6.txt", "recognition/ppocrv6_dict.txt", "41557512862dfe31970cf22407742b629725461dd84c0d8771bde9c87c2202c8", 74948),
    ("rec-cyrillic.onnx", "recognition/multi/cyrillic/v5/cyrillic_PP-OCRv5_mobile_rec_infer.onnx", "0d91040605ef7bdca6868fad6cad1664840d031e9f6d40d54607df5b50fa280a", 8073294),
    ("rec-cyrillic.txt", "recognition/multi/cyrillic/v5/ppocrv5_cyrillic_dict.txt", "90822a96058eb83f8e637ace75f90cbd36c41253f9dbdfb88fcf5a2bdd50d669", 2782),
    ("rec-korean.onnx", "recognition/multi/korean/v5/korean_PP-OCRv5_mobile_rec_infer.onnx", "ee0dfde503d787c91fd0455daae2eb85311b4b5bdcddf85a54d8c1e0adc157de", 13443278),
    ("rec-korean.txt", "recognition/multi/korean/v5/ppocrv5_korean_dict.txt", "a3792cbb41215a43e555e16ff4a7f7b18db5dd80cd058637098f0d872f2dd9d6", 47452),
    ("rec-arabic.onnx", "recognition/multi/arabic/v5/arabic_PP-OCRv5_mobile_rec_infer.onnx", "b58f7d1cc7200566aae1d56ac26c17942881958ed100ac5a07d9a6e67150cbef", 8023442),
    ("rec-arabic.txt", "recognition/multi/arabic/v5/ppocrv5_arabic_dict.txt", "f6b5baf1335408e6e1fb5cc6e8268a26769f549c2bb37268e72a6804fe269b4c", 2370),
    ("rec-greek.onnx", "recognition/multi/el/v5/el_PP-OCRv5_mobile_rec_infer.onnx", "54235f471b1ca8e356c48673125e0b14e4823496cd7bb583b24fb8808dbcd9c4", 7833230),
    ("rec-greek.txt", "recognition/multi/el/v5/ppocrv5_el_dict.txt", "17147b8921fbcc7d2bcbc69cb7dbb7ae61cc0808e6dec1b311d746ffe5f6afed", 1104),
    ("rec-thai.onnx", "recognition/multi/th/v5/th_PP-OCRv5_mobile_rec_infer.onnx", "6f07aa2af58713da04b4bdaf1524588d8051fc734db5a1ad7b7a65c1e7c7ec18", 7915510),
    ("rec-thai.txt", "recognition/multi/th/v5/ppocrv5_th_dict.txt", "eaacae5cf9b0808d9078ce1152c9ea5c6099d1f563750e66b93c12854acea31a", 1768),
    ("rec-devanagari.onnx", "recognition/multi/devanagari/v5/devanagari_PP-OCRv5_mobile_rec_infer.onnx", "932e2d53fafdfd929131c4e20133f49901288e8ec1ba03b18317a4780b21f3ce", 7936806),
    ("rec-devanagari.txt", "recognition/multi/devanagari/v5/ppocrv5_devanagari_dict.txt", "4bfb5fc511c24da3b1f3a582ae4e07ecd16601997b70b864bb34e111fc646cfe", 1944),
    ("rec-tamil.onnx", "recognition/multi/ta/v5/ta_PP-OCRv5_mobile_rec_infer.onnx", "99734f0d198fddc89869dcce54cab4c8330898bac6ab4a192ee5aef4debb023b", 7910186),
    ("rec-tamil.txt", "recognition/multi/ta/v5/ppocrv5_ta_dict.txt", "ed4c188a82743f6067809d004be1b320b3d2c53c849a9ca83f8e47e7bcd6010f", 1724),
    ("rec-telugu.onnx", "recognition/multi/te/v5/te_PP-OCRv5_mobile_rec_infer.onnx", "e068d1331426f686bcffa65b04d295359f2615429100119482e7687e91420504", 7923254),
    ("rec-telugu.txt", "recognition/multi/te/v5/ppocrv5_te_dict.txt", "3b4fa5b9a85676c59681df9155612b86d61a407a2abb074f729ae66e41301a57", 1832),
];

const ORT_RELEASE: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.31.1/";

/// ONNX Runtime 1.31.1 from Microsoft's release: archive, its size, the library
/// inside it, and the SHA-256 of that library.
struct Runtime {
    archive: &'static str,
    archive_bytes: u64,
    entry: &'static str,
    sha256: &'static str,
}

fn runtime() -> Option<Runtime> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some(Runtime {
            archive: "onnxruntime-win-x64-1.31.1.zip",
            archive_bytes: 82929944,
            entry: "onnxruntime-win-x64-1.31.1/lib/onnxruntime.dll",
            sha256: "cb2fa518b18356617f6f9f460c012501da2819ec7e5c1d80bd8f5de20492db0c",
        }),
        ("linux", "x86_64") => Some(Runtime {
            archive: "onnxruntime-linux-x64-1.31.1.tgz",
            archive_bytes: 11413655,
            entry: "onnxruntime-linux-x64-1.31.1/lib/libonnxruntime.so.1.31.1",
            sha256: "a96f132e5eb5ca04e23a7d2fc1078fb95aa591e8d71d0f237702ece3a1e0f4ea",
        }),
        ("macos", "aarch64") => Some(Runtime {
            archive: "onnxruntime-osx-arm64-1.31.1.tgz",
            archive_bytes: 36936435,
            entry: "onnxruntime-osx-arm64-1.31.1/lib/libonnxruntime.1.31.1.dylib",
            sha256: "17500d6b1e37e70f43a2c57d94233a1bc29fbcb297be0a5f8c7c13184f3307ba",
        }),
        _ => None,
    }
}

pub fn dylib_name() -> &'static str {
    if cfg!(windows) {
        "onnxruntime.dll"
    } else if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    }
}

pub fn dir() -> PathBuf {
    data_dir().join("ocr-models")
}

pub fn supported() -> bool {
    runtime().is_some()
}

pub fn installed() -> bool {
    let d = dir();
    d.join("ort").join(dylib_name()).exists() && MODELS.iter().all(|m| d.join(m.0).exists())
}

/// What the download costs (on Windows only the library is fetched from the archive).
pub fn download_bytes() -> u64 {
    let rt = match runtime() {
        Some(r) if r.archive.ends_with(".zip") => 6_200_000,
        Some(r) => r.archive_bytes,
        None => 0,
    };
    MODELS.iter().map(|m| m.3).sum::<u64>() + rt
}

fn hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub struct Progress<'a> {
    emit: Box<dyn Fn(u64, u64) + Send + Sync + 'a>,
    got: u64,
    total: u64,
    last: u64,
}

impl Progress<'_> {
    fn add(&mut self, n: u64) {
        self.got += n;
        if self.got - self.last > 256 * 1024 || self.got >= self.total {
            self.last = self.got;
            (self.emit)(self.got.min(self.total), self.total);
        }
    }
}

async fn get(http: &reqwest::Client, url: &str, range: Option<(u64, u64)>, progress: &mut Progress<'_>) -> Result<Vec<u8>, String> {
    let mut req = http.get(url).timeout(Duration::from_secs(1800));
    if let Some((a, b)) = range {
        req = req.header("Range", format!("bytes={a}-{b}"));
    }
    let mut res = req.send().await.map_err(|e| format!("Download failed ({e})"))?;
    if !res.status().is_success() {
        return Err(format!("Download failed ({})", res.status().as_u16()));
    }
    if range.is_some() && res.status().as_u16() != 206 {
        return Err("Download failed (no range support)".into());
    }
    let mut out = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| format!("Download failed ({e})"))? {
        progress.add(chunk.len() as u64);
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

async fn fetch_model(http: &reqwest::Client, remote: &str, sha: &str, progress: &mut Progress<'_>) -> Result<Vec<u8>, String> {
    let mut last = String::new();
    for base in MIRRORS {
        let before = progress.got;
        match get(http, &format!("{base}/{remote}"), None, progress).await {
            Ok(data) if hex(&data) == sha => return Ok(data),
            Ok(_) => last = "The download was damaged.".into(),
            Err(e) => last = e,
        }
        // Count only what the next mirror sends
        progress.got = before;
    }
    Err(last)
}

/// Reads one file out of a zip on a web server with range requests, so only
/// that file is downloaded (the Windows archive is 83 MB, the DLL 6 MB of it).
async fn zip_entry(http: &reqwest::Client, url: &str, size: u64, entry: &str, progress: &mut Progress<'_>) -> Result<Vec<u8>, String> {
    let bad = || "Unexpected ONNX Runtime archive".to_string();
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as u64;
    let tail_len = 65536.min(size);
    let tail = get(http, url, Some((size - tail_len, size - 1)), progress).await?;
    let eocd = tail.windows(4).rposition(|w| w == b"PK\x05\x06").ok_or_else(bad)?;
    if eocd + 22 > tail.len() {
        return Err(bad());
    }
    let (cd_size, cd_off) = (u32_at(&tail, eocd + 12), u32_at(&tail, eocd + 16));
    let cd = get(http, url, Some((cd_off, cd_off + cd_size - 1)), progress).await?;
    let mut p = 0;
    while p + 46 <= cd.len() {
        if u32_at(&cd, p) != 0x0201_4b50 {
            return Err(bad());
        }
        let method = u16_at(&cd, p + 10);
        let csize = u32_at(&cd, p + 20);
        let (nl, el, cl) = (u16_at(&cd, p + 28), u16_at(&cd, p + 30), u16_at(&cd, p + 32));
        let off = u32_at(&cd, p + 42);
        let name = cd.get(p + 46..p + 46 + nl).ok_or_else(bad)?;
        if name == entry.as_bytes() {
            let lh = get(http, url, Some((off, off + 29)), progress).await?;
            if lh.len() < 30 || u32_at(&lh, 0) != 0x0403_4b50 {
                return Err(bad());
            }
            let start = off + 30 + u16_at(&lh, 26) as u64 + u16_at(&lh, 28) as u64;
            let data = get(http, url, Some((start, start + csize - 1)), progress).await?;
            return match method {
                0 => Ok(data),
                8 => {
                    let mut out = Vec::new();
                    flate2::read::DeflateDecoder::new(&data[..]).read_to_end(&mut out).map_err(|e| e.to_string())?;
                    Ok(out)
                }
                _ => Err(bad()),
            };
        }
        p += 46 + nl + el + cl;
    }
    Err(bad())
}

/// The library out of a .tgz release (Linux, macOS).
fn tgz_entry(data: &[u8], entry: &str) -> Result<Vec<u8>, String> {
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(data));
    for e in ar.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        if e.path().map_err(|e| e.to_string())?.to_string_lossy() == entry {
            let mut out = Vec::new();
            e.read_to_end(&mut out).map_err(|e| e.to_string())?;
            return Ok(out);
        }
    }
    Err("Unexpected ONNX Runtime archive".into())
}

pub async fn fetch_runtime(http: &reqwest::Client, progress: &mut Progress<'_>) -> Result<Vec<u8>, String> {
    let rt = runtime().ok_or("Text recognition is not available on this system.")?;
    let url = format!("{ORT_RELEASE}{}", rt.archive);
    let lib = if rt.archive.ends_with(".zip") {
        zip_entry(http, &url, rt.archive_bytes, rt.entry, progress).await?
    } else {
        let data = get(http, &url, None, progress).await?;
        tgz_entry(&data, rt.entry)?
    };
    if hex(&lib) != rt.sha256 {
        return Err("The download was damaged. Please try again.".into());
    }
    Ok(lib)
}

fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let mut f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    f.write_all(data).map_err(|e| e.to_string())
}

/// Downloads everything into a temporary folder and moves it into place.
pub async fn install(app: &AppHandle, http: &reqwest::Client) -> Result<(), String> {
    if installed() {
        return Ok(());
    }
    let emit = move |got: u64, total: u64| {
        let _ = app.emit("ocr-progress", json!({ "got": got, "total": total }));
    };
    let mut progress = Progress { emit: Box::new(emit), got: 0, total: download_bytes(), last: 0 };
    let part = data_dir().join("ocr-models.part");
    let _ = std::fs::remove_dir_all(&part);
    let result = async {
        let lib = fetch_runtime(http, &mut progress).await?;
        write(&part.join("ort").join(dylib_name()), &lib)?;
        drop(lib);
        for (name, remote, sha, _) in MODELS {
            let data = fetch_model(http, remote, sha, &mut progress).await?;
            write(&part.join(name), &data)?;
        }
        let _ = std::fs::remove_dir_all(dir());
        std::fs::rename(&part, dir()).map_err(|e| e.to_string())
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&part);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Downloads the runtime the way the app does (network; run by hand).
    #[test]
    #[ignore]
    fn fetches_runtime() {
        // Behind a TLS-inspecting proxy, trust its CA (SSL_CERT_FILE)
        let mut b = reqwest::Client::builder();
        if let Ok(f) = std::env::var("SSL_CERT_FILE") {
            for c in reqwest::Certificate::from_pem_bundle(&std::fs::read(f).unwrap()).unwrap() {
                b = b.add_root_certificate(c);
            }
        }
        let http = b.build().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut p = Progress { emit: Box::new(|_, _| {}), got: 0, total: download_bytes(), last: 0 };
        let lib = rt.block_on(fetch_runtime(&http, &mut p)).unwrap();
        assert!(lib.len() > 1_000_000);
        // The Windows DLL out of the zip with range requests, from any system
        let url = format!("{ORT_RELEASE}onnxruntime-win-x64-1.31.1.zip");
        let mut p = Progress { emit: Box::new(|_, _| {}), got: 0, total: 1, last: 0 };
        let dll = rt.block_on(zip_entry(&http, &url, 82929944, "onnxruntime-win-x64-1.31.1/lib/onnxruntime.dll", &mut p)).unwrap();
        assert_eq!(hex(&dll), "cb2fa518b18356617f6f9f460c012501da2819ec7e5c1d80bd8f5de20492db0c");
        assert!(p.got < 7_000_000);
    }
}
