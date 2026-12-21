// Translation providers, ported from electron/translation.ts.
// Error messages are meant for the user and match the Electron app's.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

pub const PROVIDERS: [&str; 5] = ["mymemory", "deepl", "gemini", "deepseek", "custom"];
const DEFAULT_GEMINI: &str = "gemini-flash-lite-latest";
const DEFAULT_DEEPSEEK: &str = "deepseek-flash";
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Models {
    pub gemini: String,
    pub deepseek: String,
    pub custom: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub provider: String,
    pub models: Models,
    pub custom_base_url: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TranslationResult {
    pub translated_text: String,
    pub detected_language: String,
    pub source: String,
}

fn valid_model(v: &str) -> bool {
    !v.is_empty() && v.len() <= 100 && v.chars().all(|c| c.is_alphanumeric() || c == '_' || ".:/@+-".contains(c))
}

/// Cleans up a config read from the database or sent by the settings page.
pub fn sanitize(raw: &Value) -> Config {
    let s = |v: &Value| v.as_str().map(str::trim).map(String::from);
    let m = &raw["models"];
    let model = |v: &Value, d: &str| match s(v) {
        Some(x) if x.is_empty() || valid_model(&x) => x,
        _ => d.to_string(),
    };
    let provider = s(&raw["provider"]).filter(|p| PROVIDERS.contains(&p.as_str())).unwrap_or_else(|| "mymemory".into());
    let gemini = if m["gemini"].as_str() == Some("gemini-flash-latest") { String::new() } else { model(&m["gemini"], DEFAULT_GEMINI) };
    let deepseek = model(&m["deepseek"], DEFAULT_DEEPSEEK);
    let base = s(&raw["customBaseUrl"]).unwrap_or_default();
    Config {
        provider,
        models: Models {
            gemini: if gemini.is_empty() { DEFAULT_GEMINI.into() } else { gemini },
            deepseek: if deepseek.is_empty() { DEFAULT_DEEPSEEK.into() } else { deepseek },
            custom: model(&m["custom"], ""),
        },
        custom_base_url: if base.is_empty() || allowed_base_url(&base) { base } else { String::new() },
    }
}

/// https anywhere; plain http only to this computer (Ollama, LM Studio).
pub fn allowed_base_url(url: &str) -> bool {
    if url.len() > 300 {
        return false;
    }
    let Ok(u) = url::Url::parse(url) else { return false };
    if !u.username().is_empty() || u.password().is_some() {
        return false;
    }
    match u.scheme() {
        "https" => true,
        "http" => matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        _ => false,
    }
}

/// Full-width characters become ASCII; spaces and invisible characters go.
pub fn clean_api_key(key: &str) -> String {
    key.nfkc().filter(|c| !c.is_whitespace() && !matches!(c, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}')).collect()
}

pub fn chat_completions_url(base: &str) -> String {
    let b = base.trim_end_matches('/');
    if b.ends_with("/chat/completions") { b.to_string() } else { format!("{b}/chat/completions") }
}

pub fn deepl_target(lang: &str) -> String {
    match lang {
        "en" => "EN-US".into(),
        "pt" => "PT-PT".into(),
        "no" => "NB".into(),
        "zh-CN" => "ZH-HANS".into(),
        "zh-TW" => "ZH-HANT".into(),
        l => l.to_uppercase(),
    }
}

fn language_name(code: &str) -> &str {
    match code {
        "en" => "English", "fr" => "French", "de" => "German", "it" => "Italian", "pl" => "Polish",
        "pt" => "Portuguese", "es" => "Spanish", "tr" => "Turkish", "uk" => "Ukrainian", "vi" => "Vietnamese",
        "nl" => "Dutch", "sv" => "Swedish", "da" => "Danish", "no" => "Norwegian", "fi" => "Finnish",
        "cs" => "Czech", "ro" => "Romanian", "hu" => "Hungarian", "id" => "Indonesian", "ru" => "Russian",
        "zh-CN" => "Simplified Chinese", "zh-TW" => "Traditional Chinese", "ja" => "Japanese", "ko" => "Korean",
        "ar" => "Arabic", "el" => "Greek", "bg" => "Bulgarian",
        other => other,
    }
}

pub fn client() -> reqwest::Client {
    // reqwest follows HTTP(S)_PROXY; on Windows and macOS it also reads the system proxy.
    reqwest::Client::builder().timeout(TIMEOUT).user_agent("LinguaReader").build().expect("http client")
}

async fn call(http: &reqwest::Client, what: &str, req: impl Fn() -> reqwest::RequestBuilder) -> Result<Value, String> {
    let send = || async {
        req().send().await.map_err(|e| {
            if e.is_timeout() {
                format!("{what} did not answer within {} s. Check your connection or proxy.", TIMEOUT.as_secs())
            } else {
                format!("Could not reach {what}. Check your connection or proxy. ({e})")
            }
        })
    };
    let _ = http;
    let mut res = send().await?;
    // "High demand" and rate-limit answers are usually brief: try once more
    if matches!(res.status().as_u16(), 429 | 500 | 502 | 503) {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        res = send().await?;
    }
    let status = res.status().as_u16();
    if !res.status().is_success() {
        let body = res.text().await.unwrap_or_default();
        let detail = match serde_json::from_str::<Value>(&body) {
            Ok(p) => {
                let j = if p.is_array() { p[0].clone() } else { p };
                j["error"]["message"].as_str().or(j["message"].as_str()).or(j["responseDetails"].as_str()).or(j["error"].as_str()).unwrap_or("").to_string()
            }
            Err(_) => body,
        };
        let lower = detail.to_lowercase();
        let hint = if status == 401 || status == 403 || lower.contains("api key") || lower.contains("api_key") || lower.contains("api-key") || lower.contains("apikey") {
            " Check the API key."
        } else if status == 429 {
            " Rate limit or quota reached."
        } else if status == 503 {
            " The service is busy: try again, or pick another model in Settings."
        } else if status == 456 {
            " DeepL quota used up."
        } else {
            ""
        };
        let detail: String = detail.chars().take(200).collect();
        return Err(format!("{what} error {status}.{hint}{}", if detail.is_empty() { String::new() } else { format!(" {detail}") }));
    }
    res.json::<Value>().await.map_err(|e| format!("{what}: {e}"))
}

pub async fn mymemory(http: &reqwest::Client, text: &str, target: &str) -> Result<TranslationResult, String> {
    let pair = format!("autodetect|{target}");
    let data = call(http, "MyMemory", || http.get("https://api.mymemory.translated.net/get").query(&[("q", text), ("langpair", &pair)])).await?;
    let status_ok = match &data["responseStatus"] {
        Value::Number(n) => n.as_i64() == Some(200),
        Value::String(s) => s == "200",
        _ => false,
    };
    let Some(t) = data["responseData"]["translatedText"].as_str().filter(|_| status_ok) else {
        let detail = data["responseDetails"].as_str().filter(|s| !s.is_empty()).unwrap_or("no translation returned");
        if detail.to_uppercase().contains("DISTINCT LANGUAGES") {
            return Err("The text is already in the language you translate into. Pick another \"Translate into\" language.".into());
        }
        return Err(format!("MyMemory: {detail}"));
    };
    if data["quotaFinished"].as_bool() == Some(true) || t.to_uppercase().starts_with("MYMEMORY WARNING") {
        return Err("MyMemory free daily limit reached. Try again tomorrow, or choose another provider in Settings.".into());
    }
    Ok(TranslationResult {
        translated_text: t.to_string(),
        detected_language: data["responseData"]["detectedLanguage"].as_str().unwrap_or("").to_string(),
        source: "MyMemory (Free)".into(),
    })
}

async fn deepl(http: &reqwest::Client, key: &str, text: &str, target: &str) -> Result<TranslationResult, String> {
    let url = if key.ends_with(":fx") { "https://api-free.deepl.com/v2/translate" } else { "https://api.deepl.com/v2/translate" };
    let tl = deepl_target(target);
    let data = call(http, "DeepL", || {
        http.post(url).header("Authorization", format!("DeepL-Auth-Key {key}")).form(&[("text", text), ("target_lang", &tl)])
    })
    .await?;
    let t = &data["translations"][0];
    let Some(out) = t["text"].as_str().filter(|s| !s.is_empty()) else { return Err("DeepL returned no translation.".into()) };
    Ok(TranslationResult {
        translated_text: out.into(),
        detected_language: t["detected_source_language"].as_str().unwrap_or("").to_lowercase(),
        source: "DeepL".into(),
    })
}

pub fn llm_prompt(text: &str, target: &str) -> Value {
    let lang = language_name(target);
    json!([
        { "role": "system", "content": format!("You are the translation engine of a reading app for language learners. Translate the user's text into {lang}. If it is a single word or a short phrase, give its most likely meaning, and at most three short alternatives separated by commas. Reply with JSON only, no code fences: {{\"translation\": \"...\", \"source_language\": \"<ISO 639-1 code of the text>\"}}") },
        { "role": "user", "content": text },
    ])
}

/// Reads the model's reply: JSON as asked, or plain text if the model ignored that.
pub fn parse_llm_reply(content: &str) -> (String, String) {
    let mut s = content.trim();
    for fence in ["```json", "```JSON", "```"] {
        if let Some(rest) = s.strip_prefix(fence) {
            s = rest.trim_start();
            break;
        }
    }
    let s = s.strip_suffix("```").map(str::trim_end).unwrap_or(s);
    if let (Some(a), Some(b)) = (s.find('{'), s.rfind('}')) {
        if a < b {
            if let Ok(j) = serde_json::from_str::<Value>(&s[a..=b]) {
                if let Some(t) = j["translation"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                    let lang: String = j["source_language"].as_str().unwrap_or("").to_lowercase().chars().take(8).collect();
                    return (t.to_string(), lang);
                }
            }
        }
    }
    (s.to_string(), String::new())
}

async fn openai_compatible(http: &reqwest::Client, name: &str, url: &str, key: &str, model: &str, text: &str, target: &str) -> Result<TranslationResult, String> {
    if model.is_empty() {
        return Err(format!("{name}: set a model name in Settings."));
    }
    let body = json!({ "model": model, "messages": llm_prompt(text, target), "temperature": 0.2, "stream": false });
    let data = call(http, name, || {
        let r = http.post(url).json(&body);
        if key.is_empty() { r } else { r.bearer_auth(key) }
    })
    .await?;
    let Some(content) = data["choices"][0]["message"]["content"].as_str().filter(|c| !c.trim().is_empty()) else {
        return Err(format!("{name} returned no translation."));
    };
    let (t, lang) = parse_llm_reply(content);
    Ok(TranslationResult { translated_text: t, detected_language: lang, source: format!("{name} ({model})") })
}

/// Translates with the chosen provider. Errors carry a message meant for the user.
pub async fn translate_with(http: &reqwest::Client, config: &Config, key: impl Fn(&str) -> Option<String>, text: &str, target: &str) -> Result<TranslationResult, String> {
    match config.provider.as_str() {
        "deepl" => {
            let k = key("deepl").ok_or("DeepL: add your API key in Settings.")?;
            deepl(http, &k, text, target).await
        }
        "gemini" => {
            let k = key("gemini").ok_or("Gemini: add your API key in Settings.")?;
            openai_compatible(http, "Gemini", "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions", &k, &config.models.gemini, text, target).await
        }
        "deepseek" => {
            let k = key("deepseek").ok_or("DeepSeek: add your API key in Settings.")?;
            openai_compatible(http, "DeepSeek", "https://api.deepseek.com/chat/completions", &k, &config.models.deepseek, text, target).await
        }
        "custom" => {
            if config.custom_base_url.is_empty() {
                return Err("Custom provider: set a base URL in Settings.".into());
            }
            let k = key("custom").unwrap_or_default();
            openai_compatible(http, "Custom", &chat_completions_url(&config.custom_base_url), &k, &config.models.custom, text, target).await
        }
        _ => mymemory(http, text, target).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes() {
        let c = sanitize(&json!({ "provider": "nope", "models": { "gemini": "gemini-flash-latest", "custom": "bad model!" }, "customBaseUrl": "http://evil.com" }));
        assert_eq!(c.provider, "mymemory");
        assert_eq!(c.models.gemini, DEFAULT_GEMINI);
        assert_eq!(c.models.custom, "");
        assert_eq!(c.custom_base_url, "");
        assert!(allowed_base_url("http://localhost:11434/v1"));
        assert!(!allowed_base_url("https://u:p@x.com"));
    }

    #[test]
    fn parses_llm() {
        assert_eq!(parse_llm_reply("```json\n{\"translation\": \"cat\", \"source_language\": \"TR\"}\n```"), ("cat".into(), "tr".into()));
        assert_eq!(parse_llm_reply("just text"), ("just text".into(), "".into()));
        assert_eq!(clean_api_key(" ａｂｃ\u{200B}1 "), "abc1");
        assert_eq!(chat_completions_url("https://x/v1/"), "https://x/v1/chat/completions");
    }
}
