// Run with: npm test
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
    chatCompletionsUrl, cleanApiKey, deeplEndpoint, deeplTarget, isAllowedBaseUrl, parseLlmReply, sanitizeConfig, translateWith,
    DEFAULT_CONFIG, type FetchLike,
} from '../electron/translation.ts';

type Call = { url: string; init?: Parameters<FetchLike>[1] };
function fake(status: number, body: unknown, calls: Call[] = []): FetchLike {
    return async (url, init) => {
        calls.push({ url, init });
        const text = typeof body === 'string' ? body : JSON.stringify(body);
        return { ok: status >= 200 && status < 300, status, json: async () => JSON.parse(text), text: async () => text };
    };
}
const noKeys = async () => null;
const keys = (k: string) => async () => k;

test('translation: MyMemory success', async () => {
    const calls: Call[] = [];
    const r = await translateWith(fake(200, { responseStatus: 200, responseData: { translatedText: '你好', detectedLanguage: 'en' } }, calls), DEFAULT_CONFIG, noKeys, 'hello', 'zh-CN');
    assert.equal(r.translatedText, '你好');
    assert.match(calls[0].url, /langpair=autodetect%7Czh-CN/);
});

test('translation: MyMemory same-language error is explained', async () => {
    await assert.rejects(
        translateWith(fake(200, { responseStatus: '403', responseDetails: 'PLEASE SELECT TWO DISTINCT LANGUAGES' }), DEFAULT_CONFIG, noKeys, 'hello', 'en'),
        /already in the language/,
    );
});

test('translation: MyMemory quota warning is an error, not a translation', async () => {
    await assert.rejects(
        translateWith(fake(200, { responseStatus: 200, quotaFinished: true, responseData: { translatedText: 'MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS' } }), DEFAULT_CONFIG, noKeys, 'hello', 'tr'),
        /daily limit/,
    );
});

test('translation: network failure says to check connection or proxy', async () => {
    const broken: FetchLike = async () => { throw new TypeError('fetch failed'); };
    await assert.rejects(translateWith(broken, DEFAULT_CONFIG, noKeys, 'hello', 'tr'), /Could not reach MyMemory.*proxy/);
});

test('translation: DeepL picks free or pro endpoint and maps Chinese', async () => {
    assert.equal(deeplEndpoint('abc:fx'), 'https://api-free.deepl.com/v2/translate');
    assert.equal(deeplEndpoint('abc'), 'https://api.deepl.com/v2/translate');
    assert.equal(deeplTarget('zh-CN'), 'ZH-HANS');
    assert.equal(deeplTarget('tr'), 'TR');
    const calls: Call[] = [];
    const r = await translateWith(fake(200, { translations: [{ text: 'merhaba', detected_source_language: 'EN' }] }, calls), { ...DEFAULT_CONFIG, provider: 'deepl' }, keys('k:fx'), 'hello', 'tr');
    assert.equal(r.translatedText, 'merhaba');
    assert.equal(r.detectedLanguage, 'en');
    assert.equal(calls[0].init?.headers?.Authorization, 'DeepL-Auth-Key k:fx');
});

test('translation: missing key is reported', async () => {
    await assert.rejects(translateWith(fake(200, {}), { ...DEFAULT_CONFIG, provider: 'gemini' }, noKeys, 'hi', 'tr'), /add your API key/);
});

test('translation: Gemini and DeepSeek use chat completions with Bearer key', async () => {
    for (const [provider, url] of [['gemini', 'generativelanguage.googleapis.com'], ['deepseek', 'api.deepseek.com']] as const) {
        const calls: Call[] = [];
        const r = await translateWith(
            fake(200, { choices: [{ message: { content: '```json\n{"translation": "你好", "source_language": "EN"}\n```' } }] }, calls),
            { ...DEFAULT_CONFIG, provider }, keys('sk-1'), 'hello', 'zh-CN',
        );
        assert.equal(r.translatedText, '你好');
        assert.equal(r.detectedLanguage, 'en');
        assert.ok(calls[0].url.includes(url));
        assert.equal(calls[0].init?.headers?.Authorization, 'Bearer sk-1');
        const body = JSON.parse(calls[0].init!.body!);
        assert.match(body.messages[0].content, /Simplified Chinese/);
    }
});

test('translation: provider error text and status reach the user', async () => {
    await assert.rejects(
        translateWith(fake(401, { error: { message: 'API key not valid' } }), { ...DEFAULT_CONFIG, provider: 'deepseek' }, keys('x'), 'hi', 'tr'),
        /DeepSeek error 401\. Check the API key\. API key not valid/,
    );
});

test('translation: Gemini list-wrapped 400 error keeps its message', async () => {
    await assert.rejects(
        translateWith(fake(400, [{ error: { code: 400, message: 'API key not valid. Please pass a valid API key.' } }]), { ...DEFAULT_CONFIG, provider: 'gemini' }, keys('bad'), 'hi', 'tr'),
        /Gemini error 400\. Check the API key\. API key not valid/,
    );
});

test('translation: retries once on 503, then explains', async () => {
    const calls: Call[] = [];
    let n = 0;
    const flaky: FetchLike = async (url, init) => {
        calls.push({ url, init });
        const ok = ++n > 1;
        const body = ok ? { choices: [{ message: { content: 'merhaba' } }] } : { error: { message: 'high demand' } };
        return { ok, status: ok ? 200 : 503, json: async () => body, text: async () => JSON.stringify(body) };
    };
    const r = await translateWith(flaky, { ...DEFAULT_CONFIG, provider: 'gemini' }, keys('k'), 'hello', 'tr');
    assert.equal(r.translatedText, 'merhaba');
    assert.equal(calls.length, 2);
    await assert.rejects(
        translateWith(fake(503, { error: { message: 'high demand' } }), { ...DEFAULT_CONFIG, provider: 'gemini' }, keys('k'), 'hello', 'tr'),
        /Gemini error 503\. The service is busy/,
    );
    assert.equal(sanitizeConfig({ models: { gemini: 'gemini-flash-latest' } }).models.gemini, 'gemini-flash-lite-latest');
});

test('translation: custom endpoint', async () => {
    const calls: Call[] = [];
    const config = sanitizeConfig({ provider: 'custom', customBaseUrl: 'http://localhost:11434/v1/', models: { custom: 'qwen2.5:7b' } });
    const r = await translateWith(fake(200, { choices: [{ message: { content: 'merhaba' } }] }, calls), config, noKeys, 'hello', 'tr');
    assert.equal(calls[0].url, 'http://localhost:11434/v1/chat/completions');
    assert.equal(calls[0].init?.headers?.Authorization, undefined);
    assert.equal(r.translatedText, 'merhaba');
    await assert.rejects(translateWith(fake(200, {}), sanitizeConfig({ provider: 'custom' }), noKeys, 'x', 'tr'), /base URL/);
});

test('translation: config and URL checks', () => {
    assert.ok(isAllowedBaseUrl('https://api.openai.com/v1'));
    assert.ok(isAllowedBaseUrl('http://127.0.0.1:1234/v1'));
    assert.ok(!isAllowedBaseUrl('http://example.com/v1'));
    assert.ok(!isAllowedBaseUrl('file:///etc/passwd'));
    assert.ok(!isAllowedBaseUrl('https://user:pw@x.com'));
    assert.equal(chatCompletionsUrl('https://x.com/v1/chat/completions'), 'https://x.com/v1/chat/completions');
    const c = sanitizeConfig({ provider: 'evil', models: { gemini: 'a b c', deepseek: '' }, customBaseUrl: 'ftp://x' });
    assert.equal(c.provider, 'mymemory');
    assert.equal(c.models.gemini, DEFAULT_CONFIG.models.gemini);
    assert.equal(c.models.deepseek, DEFAULT_CONFIG.models.deepseek);
    assert.equal(c.customBaseUrl, '');
    assert.deepEqual(parseLlmReply('just text'), { translation: 'just text', sourceLanguage: '' });
});

test('translation: pasted keys are cleaned', () => {
    assert.equal(cleanApiKey(' sk-abc123\n'), 'sk-abc123');
    assert.equal(cleanApiKey('ｓｋ－ａｂｃ１２３'), 'sk-abc123'); // full-width, typed with a CJK input method
    assert.equal(cleanApiKey('\uFEFFAIza\u200Bxyz'), 'AIzaxyz');
});
