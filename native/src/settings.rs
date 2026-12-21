// Settings (src/components/SettingsPanel.tsx and its sections): appearance,
// interface language, translation, pronunciation, dictionaries, import and
// export, phone sync and about.

use crate::store::Store;
use crate::ui::Palette;
use crate::{bg, i18n, lang, speech, tr, widgets};
use eframe::egui::{self, vec2, Color32, RichText};
use serde_json::{json, Value};

type Notice = Option<(bool, String)>;

#[derive(Default)]
pub struct SettingsState {
    pub open: bool,
    pub scroll_to: Option<&'static str>,
    notice: Notice,
    // translation
    tr_loaded: bool,
    tr: Value,
    key: String,
    model: String,
    base_url: String,
    tr_notice: Notice,
    // pronunciation
    voice_lang: String,
    catalog: Option<Vec<Value>>,
    catalog_error: String,
    tts_progress: Option<Value>,
    tts_error: String,
    tts_supported: Option<bool>,
    // dictionaries
    dict_installed: Option<Vec<String>>,
    dict_available: Option<Vec<Value>>,
    dict_progress: Option<Value>,
    dict_error: String,
    // sync
    sync: Option<Value>,
    sync_status: Option<Value>,
    qr: Option<egui::TextureHandle>,
}

pub enum Out {
    None,
    OpenIo,
}

impl SettingsState {
    /// Progress and status events from the shared modules.
    pub fn on_event(&mut self, name: &str, v: &Value) {
        match name {
            "tts-progress" => self.tts_progress = Some(v.clone()),
            "dict-progress" => self.dict_progress = Some(v.clone()),
            "sync-status" => {
                if v["status"] == "stopped" {
                    self.sync = None;
                    self.qr = None;
                    self.notice = Some((false, v["message"].as_str().unwrap_or("").to_string()));
                } else {
                    self.sync_status = Some(v.clone());
                    if v["status"] == "completed" {
                        bg::run("sync-done", async {
                            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                            Ok(Value::Null)
                        });
                    }
                }
            }
            _ => {}
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        if self.sync.take().is_some() {
            crate::sync::stop_sync_server(bg::state());
        }
        self.qr = None;
        self.sync_status = None;
        self.tr_loaded = false;
    }
}

fn clean_err(e: &str) -> String {
    e.trim_start_matches("Error: ").to_string()
}

/// The pairing QR code: the shared module makes an SVG of 1×1 squares; draw it as pixels.
fn qr_texture(ctx: &egui::Context, data_url: &str) -> Option<egui::TextureHandle> {
    use base64::Engine;
    let b64 = data_url.split(',').nth(1)?;
    let svg = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(b64).ok()?).ok()?;
    let size: usize = regex::Regex::new(r#"width="(\d+)""#).ok()?.captures(&svg)?[1].parse().ok()?;
    let mut px = vec![Color32::WHITE; size * size];
    let re = regex::Regex::new(r"M(\d+) (\d+)h(\d+)v(\d+)").ok()?;
    for c in re.captures_iter(&svg) {
        let n = |i: usize| c[i].parse::<usize>().unwrap_or(0);
        let (x, y, w, h) = (n(1), n(2), n(3), n(4));
        for yy in y..(y + h).min(size) {
            for xx in x..(x + w).min(size) {
                px[yy * size + xx] = Color32::BLACK;
            }
        }
    }
    let img = egui::ColorImage::new([size, size], px);
    Some(ctx.load_texture("sync-qr", img, egui::TextureOptions::NEAREST))
}

pub fn panel(ui: &mut egui::Ui, p: &Palette, st: &mut SettingsState, store: &Store, dark: &mut bool, ui_lang: &mut String) -> Out {
    let mut out = Out::None;
    if bg::take("sync-done").is_some() && st.sync.is_some() {
        st.close_sync();
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr!("nav.settings")).size(20.0).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(egui::Button::new(RichText::new("✖").size(16.0)).frame(false)).on_hover_text(tr!("settings.close")).clicked() {
                st.close();
            }
        });
    });
    if let Some((ok, text)) = &st.notice {
        widgets::notice(ui, p, *ok, text);
    }
    let scroll_to = st.scroll_to.take();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(ui.available_width() - 8.0);
        widgets::section(ui, p, &tr!("settings.appearance"), None);
        ui.horizontal(|ui| {
            if ui.selectable_label(!*dark, tr!("settings.light")).clicked() {
                *dark = false;
            }
            if ui.selectable_label(*dark, tr!("settings.dark")).clicked() {
                *dark = true;
            }
        });

        widgets::section(ui, p, &tr!("settings.uiLanguage"), Some(&tr!("settings.uiLanguageHint")));
        let cur = match ui_lang.as_str() {
            "en" | "zh-CN" => i18n::LANGUAGES.iter().find(|l| l.0 == ui_lang.as_str()).map(|l| l.1.to_string()).unwrap_or_default(),
            _ => tr!("settings.uiLanguageSystem"),
        };
        egui::ComboBox::from_id_salt("ui-lang").selected_text(cur).width(240.0).show_ui(ui, |ui| {
            ui.selectable_value(ui_lang, "system".to_string(), tr!("settings.uiLanguageSystem"));
            for (code, name) in i18n::LANGUAGES {
                ui.selectable_value(ui_lang, code.to_string(), name);
            }
        });
        if i18n::locale() != "en" {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr!("settings.uiLanguageHelp")).size(12.5).color(p.text2));
                if ui.link(tr!("settings.uiLanguageHelpLink")).clicked() {
                    let _ = tauri_plugin_opener::open("https://github.com/yusufdinc974/LinguaReader/blob/main/docs/TRANSLATING.md");
                }
            });
        }

        widgets::section(ui, p, &tr!("settings.translation"), Some(&tr!("settings.translationHint")));
        translation(ui, p, st, store);

        let r = ui.label("");
        if scroll_to == Some("pronunciation") {
            r.scroll_to_me(Some(egui::Align::TOP));
        }
        widgets::section(ui, p, &tr!("settings.pronunciation"), Some(&tr!("settings.pronunciationHint")));
        pronunciation(ui, p, st);

        widgets::section(ui, p, &tr!("settings.dictionaries"), Some(&tr!("settings.dictionariesHint")));
        dictionaries(ui, p, st);

        widgets::section(ui, p, &tr!("settings.io"), Some(&tr!("settings.ioHint")));
        if ui.button(tr!("settings.openIo")).clicked() {
            out = Out::OpenIo;
        }

        widgets::section(ui, p, &tr!("settings.sync"), Some(&tr!("settings.syncHint")));
        sync(ui, p, st);

        widgets::section(ui, p, &tr!("settings.about"), None);
        ui.label(format!("LinguaReader v{}", env!("CARGO_PKG_VERSION")));
        crate::update::settings_row(ui, p);
        ui.add_space(20.0);
    });
    out
}

impl SettingsState {
    fn close_sync(&mut self) {
        crate::sync::stop_sync_server(bg::state());
        self.sync = None;
        self.qr = None;
        self.sync_status = None;
    }
}

// ---------------------------------------------------------------- translation

const PROVIDERS: [(&str, Option<&str>); 5] = [
    ("mymemory", None),
    ("deepl", Some("https://www.deepl.com/your-account/keys")),
    ("gemini", Some("https://aistudio.google.com/apikey")),
    ("deepseek", Some("https://platform.deepseek.com/api_keys")),
    ("custom", None),
];

fn translation(ui: &mut egui::Ui, p: &Palette, st: &mut SettingsState, store: &Store) {
    let load = |st: &mut SettingsState| {
        st.tr = crate::commands::get_translation_settings(bg::state());
        let prov = st.tr["config"]["provider"].as_str().unwrap_or("mymemory").to_string();
        st.model = st.tr["config"]["models"][&prov].as_str().unwrap_or("").to_string();
        st.base_url = st.tr["config"]["customBaseUrl"].as_str().unwrap_or("").to_string();
        st.key.clear();
    };
    if !st.tr_loaded {
        load(st);
        st.tr_loaded = true;
        st.tr_notice = None;
    }
    if let Some(r) = bg::take("tr-test") {
        st.tr_notice = Some(match r {
            Ok(v) => (true, tr!("translationSettings.works", text = v["translatedText"].as_str().unwrap_or(""), source = v["source"].as_str().unwrap_or(""))),
            Err(e) => (false, if e.trim().is_empty() { tr!("card.failedShort") } else { clean_err(&e) }),
        });
    }
    let provider = st.tr["config"]["provider"].as_str().unwrap_or("mymemory").to_string();
    let is_llm = ["gemini", "deepseek", "custom"].contains(&provider.as_str());
    let name = |id: &str| tr!(&format!("translationSettings.providers.{id}.name"));
    ui.label(tr!("translationSettings.provider"));
    let mut chosen = provider.clone();
    egui::ComboBox::from_id_salt("tr-provider").selected_text(name(&provider)).width(280.0).show_ui(ui, |ui| {
        for (id, _) in PROVIDERS {
            ui.selectable_value(&mut chosen, id.to_string(), name(id));
        }
    });
    if chosen != provider {
        let _ = crate::commands::set_translation_config(bg::state(), json!({ "provider": chosen }));
        load(st);
        st.tr_notice = None;
        return;
    }
    let info = PROVIDERS.iter().find(|x| x.0 == provider).copied().unwrap_or(("mymemory", None));
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tr!(&format!("translationSettings.providers.{provider}.note"))).size(12.5).color(p.text2));
        if let Some(url) = info.1 {
            if ui.link(tr!("translationSettings.getKey")).clicked() {
                let _ = tauri_plugin_opener::open(url);
            }
        }
    });
    if provider == "custom" {
        ui.label(tr!("translationSettings.baseUrl"));
        ui.add(egui::TextEdit::singleline(&mut st.base_url).hint_text("https://api.openai.com/v1").desired_width(f32::INFINITY));
    }
    if provider != "mymemory" {
        let ks = &st.tr["keys"][&provider];
        let saved = ks["saved"] == true;
        ui.label(if provider == "custom" { tr!("translationSettings.apiKeyOptional") } else { tr!("translationSettings.apiKey") });
        let hint = if saved { tr!("translationSettings.savedKey", hint = ks["hint"].as_str().unwrap_or("")) } else { tr!("translationSettings.pasteKey") };
        let mut save_key = None;
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut st.key).password(true).hint_text(hint).desired_width(200.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.add_enabled(!st.key.trim().is_empty(), egui::Button::new(if saved { tr!("translationSettings.replace") } else { tr!("common.save") })).clicked()
                || enter)
                && !st.key.trim().is_empty()
            {
                save_key = Some(st.key.trim().to_string());
            }
            if saved && ui.button(tr!("common.remove")).clicked() {
                save_key = Some(String::new());
            }
        });
        if let Some(k) = save_key {
            let removing = k.is_empty();
            st.tr_notice = Some(match store.set_provider_key(&provider, &k) {
                Ok(()) => (true, if removing { tr!("translationSettings.keyRemoved") } else { tr!("translationSettings.keySaved") }),
                Err(e) => (false, format!("{}{}{e}", if removing { tr!("translationSettings.keyRemoveFailed") } else { tr!("translationSettings.keySaveFailed") }, i18n::gap())),
            });
            let n = st.tr_notice.clone();
            load(st);
            st.tr_notice = n;
        }
        ui.label(RichText::new(tr!("translationSettings.keyStorage")).size(12.0).color(p.text3));
    }
    let saved_model = st.tr["config"]["models"][&provider].as_str().unwrap_or("").to_string();
    let saved_url = st.tr["config"]["customBaseUrl"].as_str().unwrap_or("").to_string();
    let dirty = is_llm && (st.model.trim() != saved_model || (provider == "custom" && st.base_url.trim() != saved_url));
    if is_llm {
        ui.label(tr!("translationSettings.model"));
        let ph = if provider == "custom" { tr!("translationSettings.modelPlaceholder") } else { String::new() };
        ui.add(egui::TextEdit::singleline(&mut st.model).hint_text(ph).desired_width(f32::INFINITY));
    }
    ui.horizontal(|ui| {
        if is_llm && ui.add_enabled(dirty, egui::Button::new(tr!("common.save"))).clicked() {
            let mut models = st.tr["config"]["models"].clone();
            models[&provider] = json!(st.model.trim());
            let patch = if provider == "custom" { json!({ "models": models, "customBaseUrl": st.base_url.trim() }) } else { json!({ "models": models }) };
            let _ = crate::commands::set_translation_config(bg::state(), patch);
            let want_url = st.base_url.trim().to_string();
            let want_model = st.model.trim().to_string();
            load(st);
            let ok = (provider != "custom" || st.tr["config"]["customBaseUrl"] == json!(want_url))
                && (want_model.is_empty() || st.tr["config"]["models"][&provider] == json!(want_model));
            st.tr_notice = Some(if ok { (true, tr!("translationSettings.saved")) } else { (false, tr!("translationSettings.saveFailed")) });
        }
        let busy = bg::busy("tr-test");
        if busy {
            ui.spinner();
        }
        if ui.add_enabled(!busy && !dirty, egui::Button::new(tr!("translationSettings.test"))).clicked() {
            st.tr_notice = None;
            let target = store.setting("native_target_lang").unwrap_or_else(|| "tr".into());
            let text = if target == "en" { "Bonjour, comment ça va ?" } else { "Hello, how are you?" }.to_string();
            bg::run("tr-test", async move {
                let opts = serde_json::from_value(json!({ "noFallback": true })).ok();
                bg::val(crate::commands::translate_text(bg::state(), text, Some(target), opts).await)
            });
        }
    });
    if let Some((ok, t)) = &st.tr_notice {
        widgets::notice(ui, p, *ok, t);
    }
}

// ---------------------------------------------------------------- pronunciation

fn voice_help() -> String {
    if cfg!(windows) {
        tr!("voices.helpWindows")
    } else if cfg!(target_os = "macos") {
        tr!("voices.helpMac")
    } else {
        tr!("voices.helpLinux")
    }
}

fn mb(n: f64) -> String {
    format!("{} MB", (n / 1e6).round().max(1.0))
}

fn pronunciation(ui: &mut egui::Ui, p: &Palette, st: &mut SettingsState) {
    let learn = lang::learn_lang();
    if st.voice_lang.is_empty() {
        st.voice_lang = if learn.is_empty() { "en".into() } else { learn.clone() };
    }
    if st.tts_supported.is_none() {
        st.tts_supported = Some(crate::tts::tts_status()["supported"] == true);
    }
    if let Some(r) = bg::take("tts-catalog") {
        match r {
            Ok(v) => st.catalog = Some(v.as_array().cloned().unwrap_or_default()),
            Err(e) => st.catalog_error = clean_err(&e),
        }
    }
    if let Some(r) = bg::take("tts-install") {
        st.tts_progress = None;
        match r {
            Ok(v) => {
                let keys: Vec<String> = v["keys"].as_array().map(|a| a.iter().filter_map(|k| k.as_str().map(String::from)).collect()).unwrap_or_default();
                speech::set_piper(keys);
                let key = v["key"].as_str().unwrap_or("").to_string();
                speech::set_voice_pref(&st.voice_lang, &format!("piper:{key}"));
                speech::speak("tts-sample", &lang::sample(&st.voice_lang), Some(st.voice_lang.clone()), 0.9);
            }
            Err(e) => st.tts_error = clean_err(&e),
        }
    }
    if let Some(Ok(v)) = bg::take("tts-test") {
        st.tts_error = match speech::outcome(&v) {
            speech::Outcome::Ok => String::new(),
            speech::Outcome::NoVoice(_) => tr!("voices.noVoiceFor", language = lang::name(&st.voice_lang)),
            speech::Outcome::Failed(m) if !m.is_empty() => m,
            _ => tr!("voices.playFailed"),
        };
    }
    let _ = bg::take("tts-sample");

    ui.label(tr!("voices.learning"));
    let mut l = learn.clone();
    let shown = if l.is_empty() { tr!("voices.notSet") } else { lang::name(&l) };
    egui::ComboBox::from_id_salt("learn-lang").selected_text(shown).width(240.0).show_ui(ui, |ui| {
        ui.selectable_value(&mut l, String::new(), tr!("voices.notSet"));
        for c in lang::LEARN {
            ui.selectable_value(&mut l, c.to_string(), lang::name(c));
        }
    });
    if l != learn {
        speech::set_learn_lang(&l);
        if !l.is_empty() {
            st.voice_lang = l.clone();
        }
    }
    ui.label(RichText::new(tr!("voices.learningHint")).size(12.0).color(p.text3));
    ui.add_space(8.0);
    ui.label(tr!("voices.voiceFor"));
    let vl = st.voice_lang.clone();
    let system = speech::system_voices(Some(&vl));
    let natural: Vec<String> = speech::piper_voices().into_iter().filter(|k| speech::piper_family(k) == vl).collect();
    let pref = speech::voice_pref(&vl);
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("voice-lang").selected_text(lang::name(&vl)).width(130.0).show_ui(ui, |ui| {
            for c in lang::LEARN {
                ui.selectable_value(&mut st.voice_lang, c.to_string(), lang::name(c));
            }
        });
        let mut choice = pref.clone();
        let label = if pref.is_empty() {
            tr!("voices.best")
        } else if let Some(k) = pref.strip_prefix("piper:") {
            tr!("voices.naturalOption", name = speech::voice_label(k))
        } else {
            system.iter().find(|v| Some(v.id.as_str()) == pref.strip_prefix("system:")).map(|v| v.name.clone()).unwrap_or_else(|| tr!("voices.best"))
        };
        egui::ComboBox::from_id_salt("voice").selected_text(label).width(180.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut choice, String::new(), tr!("voices.best"));
            for k in &natural {
                ui.selectable_value(&mut choice, format!("piper:{k}"), tr!("voices.naturalOption", name = speech::voice_label(k)));
            }
            for v in &system {
                ui.selectable_value(&mut choice, format!("system:{}", v.id), &v.name);
            }
        });
        if choice != pref {
            speech::set_voice_pref(&vl, &choice);
        }
        if ui
            .add_enabled(!(system.is_empty() && natural.is_empty()), egui::Button::new(format!("🔊 {}", tr!("voices.test"))))
            .on_hover_text(tr!("voices.playSample"))
            .clicked()
        {
            st.tts_error.clear();
            speech::speak("tts-test", &lang::sample(&vl), Some(vl.clone()), 0.9);
        }
    });
    let supported = st.tts_supported == Some(true);
    if system.is_empty() && natural.is_empty() {
        let g = i18n::gap();
        let more = if supported { tr!("voices.downloadOrAdd") } else { tr!("voices.addOne") };
        ui.label(RichText::new(format!("{}{g}{more}{g}{}", tr!("voices.noSystemVoice", language = lang::name(&vl)), voice_help())).size(12.5).color(p.text2));
    }
    if supported {
        ui.add_space(8.0);
        ui.label(RichText::new(tr!("voices.natural")).strong());
        ui.label(RichText::new(tr!("voices.naturalHint")).size(12.0).color(p.text2));
        for k in &natural {
            ui.horizontal(|ui| {
                ui.label(speech::voice_label(k));
                if ui.small_button("🗑").on_hover_text(tr!("voices.remove")).clicked() {
                    let keys = crate::tts::tts_remove(bg::state(), k.clone());
                    speech::set_piper(keys);
                    if pref == format!("piper:{k}") {
                        speech::set_voice_pref(&vl, "");
                    }
                }
            });
        }
        match &st.catalog {
            None => {
                let busy = bg::busy("tts-catalog");
                ui.horizontal(|ui| {
                    if busy {
                        ui.spinner();
                    }
                    if ui.add_enabled(!busy, egui::Button::new(format!("⬇ {}", tr!("voices.find", language = lang::name(&vl))))).clicked() {
                        st.catalog_error.clear();
                        bg::run("tts-catalog", async { bg::val(crate::tts::tts_catalog(bg::state()).await) });
                    }
                });
            }
            Some(cat) => {
                let rank = |v: &Value| {
                    let k = v["key"].as_str().unwrap_or("");
                    if k.contains("-kokoro_") {
                        0
                    } else if v["quality"] == "medium" {
                        1
                    } else {
                        2
                    }
                };
                let mut offered: Vec<&Value> = cat.iter().filter(|v| v["family"].as_str() == Some(vl.as_str())).collect();
                offered.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a["key"].as_str().cmp(&b["key"].as_str())));
                if offered.is_empty() {
                    ui.label(RichText::new(tr!("voices.noneFor", language = lang::name(&vl))).color(p.text2));
                }
                let installing = bg::busy("tts-install");
                for v in offered.into_iter().filter(|v| !natural.iter().any(|k| Some(k.as_str()) == v["key"].as_str())) {
                    let key = v["key"].as_str().unwrap_or("").to_string();
                    ui.horizontal(|ui| {
                        ui.label(v["name"].as_str().unwrap_or(&key));
                        let country = v["country"].as_str().filter(|c| !c.is_empty()).or(v["code"].as_str()).unwrap_or("");
                        ui.label(
                            RichText::new(format!("· {country} · {} · {}", v["quality"].as_str().unwrap_or(""), mb(v["sizeBytes"].as_f64().unwrap_or(0.0))))
                                .size(12.0)
                                .color(p.text3),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mine = st.tts_progress.as_ref().is_some_and(|p| p["key"].as_str() == Some(key.as_str())) && installing;
                            if mine {
                                let pr = st.tts_progress.as_ref().unwrap();
                                let total = pr["total"].as_f64().unwrap_or(0.0);
                                let pct = if total > 0.0 { format!("{}%", (pr["got"].as_f64().unwrap_or(0.0) / total * 100.0).round()) } else { String::new() };
                                let stage = if pr["stage"] == "engine" { tr!("voices.engine") } else { tr!("voices.voice") };
                                ui.label(format!("{stage} {pct}"));
                                ui.spinner();
                            } else if ui.add_enabled(!installing, egui::Button::new(tr!("update.download"))).clicked() {
                                st.tts_error.clear();
                                st.tts_progress = Some(json!({ "key": key, "stage": "voice", "got": 0, "total": 0 }));
                                let k = key.clone();
                                bg::run("tts-install", async move {
                                    let keys = crate::tts::tts_install(bg::app(), bg::state(), k.clone()).await?;
                                    Ok(json!({ "keys": keys, "key": k }))
                                });
                            }
                        });
                    });
                }
            }
        }
        if !st.catalog_error.is_empty() {
            widgets::notice(ui, p, false, &st.catalog_error);
        }
    }
    if !st.tts_error.is_empty() {
        widgets::notice(ui, p, false, &st.tts_error);
    }
}

// ---------------------------------------------------------------- dictionaries

fn dictionaries(ui: &mut egui::Ui, p: &Palette, st: &mut SettingsState) {
    if st.dict_installed.is_none() {
        st.dict_installed = Some(crate::dictionary::dict_status());
    }
    if let Some(r) = bg::take("dict-available") {
        match r {
            Ok(v) => st.dict_available = Some(v.as_array().cloned().unwrap_or_default()),
            Err(e) => st.dict_error = clean_err(&e),
        }
    }
    if let Some(r) = bg::take("dict-install") {
        st.dict_progress = None;
        match r {
            Ok(v) => st.dict_installed = Some(serde_json::from_value(v).unwrap_or_default()),
            Err(e) => st.dict_error = clean_err(&e),
        }
        crate::reader::forget_dictionaries();
    }
    let installed = st.dict_installed.clone().unwrap_or_default();
    for l in &installed {
        ui.horizontal(|ui| {
            ui.label(lang::name(l));
            if ui.small_button("🗑").on_hover_text(tr!("dictSettings.removeNamed", language = lang::name(l))).clicked() {
                st.dict_installed = Some(crate::dictionary::dict_remove(bg::state(), l.clone()));
                crate::reader::forget_dictionaries();
            }
        });
    }
    match &st.dict_available {
        None => {
            let busy = bg::busy("dict-available");
            ui.horizontal(|ui| {
                if busy {
                    ui.spinner();
                }
                let label = if installed.is_empty() { tr!("dictSettings.choose") } else { tr!("dictSettings.add") };
                if ui.add_enabled(!busy, egui::Button::new(format!("⬇ {label}"))).clicked() {
                    st.dict_error.clear();
                    bg::run("dict-available", async { bg::val(crate::dictionary::dict_available(bg::state()).await) });
                }
            });
        }
        Some(av) => {
            let mut sorted: Vec<&Value> = av.iter().filter(|d| !installed.iter().any(|l| Some(l.as_str()) == d["lang"].as_str())).collect();
            sorted.sort_by_key(|d| lang::name(d["lang"].as_str().unwrap_or("")));
            let installing = bg::busy("dict-install");
            egui::ScrollArea::vertical().id_salt("dicts").max_height(220.0).show(ui, |ui| {
                for d in sorted {
                    let l = d["lang"].as_str().unwrap_or("").to_string();
                    let n = d["entries"].as_i64().unwrap_or(0);
                    ui.horizontal(|ui| {
                        ui.label(lang::name(&l));
                        let size = tr!("dictSettings.size", count = n, words = n.to_string(), mb = ((d["bytes"].as_f64().unwrap_or(0.0) / 1e6).round().max(1.0) as i64));
                        ui.label(RichText::new(format!("· {size}")).size(12.0).color(p.text3));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mine = installing && st.dict_progress.as_ref().map(|p| p["lang"].as_str() == Some(l.as_str())).unwrap_or(false);
                            if mine {
                                let pr = st.dict_progress.as_ref().unwrap();
                                let t = pr["total"].as_f64().unwrap_or(0.0);
                                if t > 0.0 {
                                    ui.label(format!("{}%", (pr["got"].as_f64().unwrap_or(0.0) / t * 100.0).round()));
                                }
                                ui.spinner();
                            } else if ui.add_enabled(!installing, egui::Button::new(tr!("update.download"))).clicked() {
                                st.dict_error.clear();
                                st.dict_progress = Some(json!({ "lang": l, "got": 0, "total": 0 }));
                                let l2 = l.clone();
                                bg::run("dict-install", async move { bg::val(crate::dictionary::dict_install(bg::app(), bg::state(), l2).await) });
                            }
                        });
                    });
                }
            });
        }
    }
    if !st.dict_error.is_empty() {
        widgets::notice(ui, p, false, &st.dict_error);
    }
    ui.label(RichText::new(tr!("dictSettings.note")).size(12.0).color(p.text3));
}

// ---------------------------------------------------------------- phone sync

fn sync(ui: &mut egui::Ui, p: &Palette, st: &mut SettingsState) {
    match st.sync.clone() {
        None => {
            if ui.button(tr!("settings.showCode")).clicked() {
                let r = crate::sync::start_sync_server(bg::app(), bg::state());
                if r["success"] == true {
                    st.qr = qr_texture(ui.ctx(), r["info"]["qrDataURL"].as_str().unwrap_or(""));
                    st.sync = Some(r["info"].clone());
                    st.sync_status = None;
                } else {
                    st.notice = Some((false, r["error"].as_str().map(String::from).unwrap_or_else(|| tr!("settings.syncFailed"))));
                }
            }
        }
        Some(info) => {
            egui::Frame::new().fill(p.surface).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(t) = &st.qr {
                        ui.add(egui::Image::new(t).fit_to_exact_size(vec2(150.0, 150.0))).on_hover_text(tr!("settings.qrAlt"));
                    }
                    ui.vertical(|ui| {
                        ui.label(tr!("settings.syncHow", button = tr!("settings.syncButton")));
                        ui.label(RichText::new(tr!("settings.codeExpiry")).size(12.0).color(p.text2));
                        ui.label(RichText::new(format!("{}:{}", info["ip"].as_str().unwrap_or(""), info["port"])).monospace().color(p.text3));
                        if let Some(s) = &st.sync_status {
                            let icon = match s["status"].as_str() {
                                Some("completed") => "✔",
                                Some("error") => "⚠",
                                _ => "…",
                            };
                            ui.label(format!("{icon} {}", s["message"].as_str().unwrap_or("")));
                        }
                        let done = st.sync_status.as_ref().is_some_and(|s| s["status"] == "completed");
                        if ui.button(if done { tr!("common.done") } else { tr!("settings.stop") }).clicked() {
                            st.close_sync();
                        }
                    });
                });
            });
        }
    }
}
