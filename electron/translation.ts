// Translation providers. Pure functions over a fetch implementation, so the
// main process can pass Electron's net.fetch (which follows the system proxy)
// and tests can pass a fake.

export type ProviderId = 'mymemory' | 'deepl' | 'gemini' | 'deepseek' | 'custom';
export const PROVIDERS: ProviderId[] = ['mymemory', 'deepl', 'gemini', 'deepseek', 'custom'];

export interface TranslationConfig {
    provider: ProviderId;
    /** Model name per LLM provider. */
    models: { gemini: string; deepseek: string; custom: string };
    /** Base URL of the custom OpenAI-compatible endpoint, e.g. https://api.openai.com/v1 */
    customBaseUrl: string;
}

export const DEFAULT_MODELS = { gemini: 'gemini-flash-lite-latest', deepseek: 'deepseek-flash', custom: '' };

export const DEFAULT_CONFIG: TranslationConfig = {
    provider: 'mymemory',
    models: { ...DEFAULT_MODELS },
    customBaseUrl: '',
};

export interface TranslationResult {
    translatedText: string;
    detectedLanguage: string;
    source: string;
}

export type FetchLike = (url: string, init?: { method?: string; headers?: Record<string, string>; body?: string; signal?: AbortSignal }) => Promise<{
    ok: boolean;
    status: number;
    json(): Promise<any>;
    text(): Promise<string>;
}>;

/** Language names for the LLM prompt, keyed by the app's target codes. */
export const LANGUAGE_NAMES: Record<string, string> = {
    en: 'English', fr: 'French', de: 'German', it: 'Italian', pl: 'Polish', pt: 'Portuguese', es: 'Spanish',
    tr: 'Turkish', uk: 'Ukrainian', vi: 'Vietnamese', nl: 'Dutch', sv: 'Swedish', da: 'Danish', no: 'Norwegian',
    fi: 'Finnish', cs: 'Czech', ro: 'Romanian', hu: 'Hungarian', id: 'Indonesian', ru: 'Russian',
    'zh-CN': 'Simplified Chinese', 'zh-TW': 'Traditional Chinese', ja: 'Japanese', ko: 'Korean', ar: 'Arabic',
    el: 'Greek', bg: 'Bulgarian',
};

/**
 * Cleans a pasted key: full-width characters (typed with a CJK input method) become
 * plain ASCII, and spaces, line breaks and invisible characters are removed.
 */
export function cleanApiKey(key: string): string {
    return key.normalize('NFKC').replace(/[\s\u200B-\u200D\u2060\uFEFF]/g, '');
}

const TIMEOUT_MS = 30_000;
const RETRY_STATUSES = new Set([429, 500, 502, 503]);
const sleep = (ms: number) => new Promise(r => setTimeout(r, ms));
const MODEL_RE = /^[\w.:/@+-]{1,100}$/;

/** Cleans up a config read from the database or sent by the settings page. */
export function sanitizeConfig(raw: unknown): TranslationConfig {
    const r = (raw && typeof raw === 'object' ? raw : {}) as Partial<TranslationConfig>;
    const m = (r.models && typeof r.models === 'object' ? r.models : {}) as Partial<TranslationConfig['models']>;
    const model = (v: unknown, d: string) => (typeof v === 'string' && (v === '' || MODEL_RE.test(v.trim())) ? v.trim() : d);
    return {
        provider: PROVIDERS.includes(r.provider as ProviderId) ? (r.provider as ProviderId) : 'mymemory',
        models: {
            // gemini-flash-latest was the first default: often overloaded (503) and slow, so move it to the lite model
            gemini: (m.gemini === 'gemini-flash-latest' ? '' : model(m.gemini, DEFAULT_MODELS.gemini)) || DEFAULT_MODELS.gemini,
            deepseek: model(m.deepseek, DEFAULT_MODELS.deepseek) || DEFAULT_MODELS.deepseek,
            custom: model(m.custom, ''),
        },
        customBaseUrl: typeof r.customBaseUrl === 'string' && (r.customBaseUrl === '' || isAllowedBaseUrl(r.customBaseUrl.trim())) ? r.customBaseUrl.trim() : '',
    };
}

/** https anywhere; plain http only to this computer (Ollama, LM Studio). */
export function isAllowedBaseUrl(url: string): boolean {
    if (url.length > 300) return false;
    try {
        const u = new URL(url);
        if (u.username || u.password) return false;
        if (u.protocol === 'https:') return true;
        return u.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(u.hostname);
    } catch {
        return false;
    }
}

/** https://host/v1 → https://host/v1/chat/completions (a full URL is kept as it is). */
export function chatCompletionsUrl(base: string): string {
    const b = base.replace(/\/+$/, '');
    return /\/chat\/completions$/.test(b) ? b : `${b}/chat/completions`;
}

export function deeplTarget(lang: string): string {
    const map: Record<string, string> = { en: 'EN-US', pt: 'PT-PT', no: 'NB', 'zh-CN': 'ZH-HANS', 'zh-TW': 'ZH-HANT' };
    return map[lang] ?? lang.toUpperCase();
}

export function deeplEndpoint(key: string): string {
    // Free-plan keys end in ":fx"; Pro keys only work on api.deepl.com.
    return key.endsWith(':fx') ? 'https://api-free.deepl.com/v2/translate' : 'https://api.deepl.com/v2/translate';
}

class TranslationError extends Error {}

async function call(fetchImpl: FetchLike, what: string, url: string, init: Parameters<FetchLike>[1], retryDelayMs = 1500) {
    let res;
    try {
        res = await fetchImpl(url, { ...init, signal: AbortSignal.timeout(TIMEOUT_MS) });
        // "High demand" and rate-limit answers are usually brief: try once more
        if (RETRY_STATUSES.has(res.status)) {
            await sleep(retryDelayMs);
            res = await fetchImpl(url, { ...init, signal: AbortSignal.timeout(TIMEOUT_MS) });
        }
    } catch (e) {
        const name = (e as Error)?.name;
        if (name === 'TimeoutError' || name === 'AbortError') throw new TranslationError(`${what} did not answer within ${TIMEOUT_MS / 1000} s. Check your connection or proxy.`);
        throw new TranslationError(`Could not reach ${what}. Check your connection or proxy. (${(e as Error)?.message ?? e})`);
    }
    if (!res.ok) {
        let detail = '';
        try {
            const body = await res.text();
            try {
                // Gemini wraps its error in a list: [{"error": {...}}]
                const parsed = JSON.parse(body);
                const j = Array.isArray(parsed) ? parsed[0] : parsed;
                detail = j?.error?.message ?? j?.message ?? j?.responseDetails ?? (typeof j?.error === 'string' ? j.error : '') ?? '';
            } catch {
                detail = body;
            }
        } catch { /* no body */ }
        const hint = res.status === 401 || res.status === 403 || /api[ _-]?key/i.test(String(detail)) ? ' Check the API key.' : res.status === 429 ? ' Rate limit or quota reached.' : res.status === 503 ? ' The service is busy: try again, or pick another model in Settings.' : res.status === 456 ? ' DeepL quota used up.' : '';
        throw new TranslationError(`${what} error ${res.status}.${hint}${detail ? ` ${String(detail).slice(0, 200)}` : ''}`);
    }
    return res.json();
}

export async function translateMyMemory(fetchImpl: FetchLike, text: string, target: string): Promise<TranslationResult> {
    const url = `https://api.mymemory.translated.net/get?q=${encodeURIComponent(text)}&langpair=${encodeURIComponent(`autodetect|${target}`)}`;
    const data = await call(fetchImpl, 'MyMemory', url, {});
    // responseStatus is a number on success and sometimes a string on errors
    if (Number(data?.responseStatus) !== 200 || typeof data?.responseData?.translatedText !== 'string') {
        const detail = String(data?.responseDetails || 'no translation returned');
        if (/DISTINCT LANGUAGES/i.test(detail)) throw new TranslationError('The text is already in the language you translate into. Pick another "Translate into" language.');
        throw new TranslationError(`MyMemory: ${detail}`);
    }
    if (data.quotaFinished || /^MYMEMORY WARNING/i.test(data.responseData.translatedText)) {
        throw new TranslationError('MyMemory free daily limit reached. Try again tomorrow, or choose another provider in Settings.');
    }
    return { translatedText: data.responseData.translatedText, detectedLanguage: data.responseData.detectedLanguage ?? '', source: 'MyMemory (Free)' };
}

export async function translateDeepl(fetchImpl: FetchLike, key: string, text: string, target: string): Promise<TranslationResult> {
    const data = await call(fetchImpl, 'DeepL', deeplEndpoint(key), {
        method: 'POST',
        headers: { Authorization: `DeepL-Auth-Key ${key}`, 'Content-Type': 'application/x-www-form-urlencoded' },
        body: new URLSearchParams({ text, target_lang: deeplTarget(target) }).toString(),
    });
    const t = data?.translations?.[0];
    if (!t?.text) throw new TranslationError('DeepL returned no translation.');
    return { translatedText: t.text, detectedLanguage: String(t.detected_source_language ?? '').toLowerCase(), source: 'DeepL' };
}

export function llmPrompt(text: string, target: string) {
    const lang = LANGUAGE_NAMES[target] ?? target;
    return [
        {
            role: 'system',
            content:
                `You are the translation engine of a reading app for language learners. Translate the user's text into ${lang}. ` +
                'If it is a single word or a short phrase, give its most likely meaning, and at most three short alternatives separated by commas. ' +
                'Reply with JSON only, no code fences: {"translation": "...", "source_language": "<ISO 639-1 code of the text>"}',
        },
        { role: 'user', content: text },
    ];
}

/** Reads the model's reply: JSON as asked, or plain text if the model ignored that. */
export function parseLlmReply(content: string): { translation: string; sourceLanguage: string } {
    const s = content.trim().replace(/^```(?:json)?\s*/i, '').replace(/\s*```$/, '');
    try {
        const j = JSON.parse(s.slice(s.indexOf('{'), s.lastIndexOf('}') + 1));
        if (typeof j?.translation === 'string' && j.translation.trim()) {
            return { translation: j.translation.trim(), sourceLanguage: typeof j.source_language === 'string' ? j.source_language.toLowerCase().slice(0, 8) : '' };
        }
    } catch { /* not JSON */ }
    return { translation: s, sourceLanguage: '' };
}

export async function translateOpenAiCompatible(
    fetchImpl: FetchLike,
    opts: { name: string; url: string; key: string; model: string },
    text: string,
    target: string,
): Promise<TranslationResult> {
    if (!opts.model) throw new TranslationError(`${opts.name}: set a model name in Settings.`);
    const headers: Record<string, string> = { 'Content-Type': 'application/json' };
    if (opts.key) headers.Authorization = `Bearer ${opts.key}`;
    const data = await call(fetchImpl, opts.name, opts.url, {
        method: 'POST',
        headers,
        body: JSON.stringify({ model: opts.model, messages: llmPrompt(text, target), temperature: 0.2, stream: false }),
    });
    const content = data?.choices?.[0]?.message?.content;
    if (typeof content !== 'string' || !content.trim()) throw new TranslationError(`${opts.name} returned no translation.`);
    const { translation, sourceLanguage } = parseLlmReply(content);
    return { translatedText: translation, detectedLanguage: sourceLanguage, source: `${opts.name} (${opts.model})` };
}

export type KeyLookup = (p: 'deepl' | 'gemini' | 'deepseek' | 'custom') => Promise<string | null>;

/** Translates with the chosen provider. Errors carry a message meant for the user. */
export async function translateWith(
    fetchImpl: FetchLike,
    config: TranslationConfig,
    getKey: KeyLookup,
    text: string,
    target: string,
): Promise<TranslationResult> {
    switch (config.provider) {
        case 'deepl': {
            const key = await getKey('deepl');
            if (!key) throw new TranslationError('DeepL: add your API key in Settings.');
            return translateDeepl(fetchImpl, key, text, target);
        }
        case 'gemini': {
            const key = await getKey('gemini');
            if (!key) throw new TranslationError('Gemini: add your API key in Settings.');
            return translateOpenAiCompatible(fetchImpl, { name: 'Gemini', url: 'https://generativelanguage.googleapis.com/v1beta/openai/chat/completions', key, model: config.models.gemini }, text, target);
        }
        case 'deepseek': {
            const key = await getKey('deepseek');
            if (!key) throw new TranslationError('DeepSeek: add your API key in Settings.');
            return translateOpenAiCompatible(fetchImpl, { name: 'DeepSeek', url: 'https://api.deepseek.com/chat/completions', key, model: config.models.deepseek }, text, target);
        }
        case 'custom': {
            if (!config.customBaseUrl) throw new TranslationError('Custom provider: set a base URL in Settings.');
            const key = (await getKey('custom')) ?? '';
            return translateOpenAiCompatible(fetchImpl, { name: 'Custom', url: chatCompletionsUrl(config.customBaseUrl), key, model: config.models.custom }, text, target);
        }
        default:
            return translateMyMemory(fetchImpl, text, target);
    }
}
