import { useEffect, useState } from 'react';
import { Check, AlertCircle, Loader2 } from 'lucide-react';
import { translateText, translationErrorMessage } from '../services/translationService';
import { sentenceGap, useT, type MessageKey } from '../i18n';

type Provider = TranslationSettings['config']['provider'];
type KeyProvider = Exclude<Provider, 'mymemory'>;
type Notice = { type: 'ok' | 'error'; text: string } | null;

/** name and note are keys under translationSettings.providers.<id> */
const PROVIDERS: { id: Provider; keyUrl?: string }[] = [
    { id: 'mymemory' },
    { id: 'deepl', keyUrl: 'https://www.deepl.com/your-account/keys' },
    { id: 'gemini', keyUrl: 'https://aistudio.google.com/apikey' },
    { id: 'deepseek', keyUrl: 'https://platform.deepseek.com/api_keys' },
    { id: 'custom' },
];

export default function TranslationSettings({ open }: { open: boolean }) {
    const t = useT();
    const providerText = (id: Provider, part: 'name' | 'note') => t(`translationSettings.providers.${id}.${part}` as MessageKey);
    const [settings, setSettings] = useState<TranslationSettings | null>(null);
    const [key, setKey] = useState('');
    const [model, setModel] = useState('');
    const [baseUrl, setBaseUrl] = useState('');
    const [busy, setBusy] = useState<'key' | 'save' | 'test' | null>(null);
    const [notice, setNotice] = useState<Notice>(null);

    const load = async () => {
        const s = await window.electronAPI.getTranslationSettings();
        setSettings(s);
        return s;
    };

    useEffect(() => {
        if (!open) return;
        setKey('');
        setNotice(null);
        load();
    }, [open]);

    const provider = settings?.config.provider ?? 'mymemory';
    const isLlm = provider === 'gemini' || provider === 'deepseek' || provider === 'custom';

    // Fill the model and URL fields from the saved config when the provider changes
    useEffect(() => {
        if (!settings) return;
        setKey('');
        setModel(isLlm ? settings.config.models[provider as 'gemini' | 'deepseek' | 'custom'] : '');
        setBaseUrl(settings.config.customBaseUrl);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [provider, settings?.config]);

    if (!settings) return null;
    const info = PROVIDERS.find(p => p.id === provider)!;
    const keyStatus = provider === 'mymemory' ? null : settings.keys[provider as KeyProvider];

    const flash = (n: Notice) => {
        setNotice(n);
        if (n?.type === 'ok') setTimeout(() => setNotice(c => (c === n ? null : c)), 3500);
    };

    const choose = async (p: Provider) => {
        await window.electronAPI.setTranslationConfig({ provider: p });
        setNotice(null);
        await load();
    };

    const saveKey = async (value: string) => {
        if (provider === 'mymemory') return;
        setBusy('key');
        try {
            const r = await window.electronAPI.setProviderKey(provider, value);
            if (!r.ok) throw new Error(r.error);
            setKey('');
            await load();
            flash({ type: 'ok', text: value ? t('translationSettings.keySaved') : t('translationSettings.keyRemoved') });
        } catch (e) {
            const reason = (e as Error)?.message;
            flash({ type: 'error', text: (value ? t('translationSettings.keySaveFailed') : t('translationSettings.keyRemoveFailed')) + (reason ? sentenceGap(t.locale) + reason : '') });
        } finally {
            setBusy(null);
        }
    };

    const saveDetails = async () => {
        if (!isLlm) return;
        setBusy('save');
        try {
            const models = { ...settings.config.models, [provider]: model.trim() };
            const ok = await window.electronAPI.setTranslationConfig(provider === 'custom' ? { models, customBaseUrl: baseUrl.trim() } : { models });
            const s = await load();
            if (!ok || (provider === 'custom' && s.config.customBaseUrl !== baseUrl.trim()) || s.config.models[provider] !== (model.trim() || s.config.models[provider])) {
                throw new Error();
            }
            flash({ type: 'ok', text: t('translationSettings.saved') });
        } catch {
            flash({ type: 'error', text: t('translationSettings.saveFailed') });
        } finally {
            setBusy(null);
        }
    };

    const test = async () => {
        setBusy('test');
        setNotice(null);
        try {
            const target = localStorage.getItem('targetLang') || 'tr';
            const r = await translateText(target === 'en' ? 'Bonjour, comment ça va ?' : 'Hello, how are you?', target, { noFallback: true });
            flash({ type: 'ok', text: t('translationSettings.works', { text: r.translatedText, source: r.source ?? '' }) });
        } catch (e) {
            flash({ type: 'error', text: translationErrorMessage(e) });
        } finally {
            setBusy(null);
        }
    };

    const dirty = isLlm && (model.trim() !== settings.config.models[provider as 'gemini' | 'deepseek' | 'custom'] || (provider === 'custom' && baseUrl.trim() !== settings.config.customBaseUrl));

    return (
        <div className="space-y-3">
            <div>
                <label className="label block mb-1.5" htmlFor="tr-provider">{t('translationSettings.provider')}</label>
                <select id="tr-provider" className="field" value={provider} onChange={e => choose(e.target.value as Provider)}>
                    {PROVIDERS.map(p => <option key={p.id} value={p.id}>{providerText(p.id, 'name')}</option>)}
                </select>
                <p className="text-[12px] faint mt-1.5">
                    {providerText(info.id, 'note')}
                    {info.keyUrl && <> <a href={info.keyUrl} target="_blank" rel="noreferrer" style={{ color: 'var(--accent)' }}>{t('translationSettings.getKey')}</a></>}
                </p>
            </div>

            {provider === 'custom' && (
                <div>
                    <label className="label block mb-1.5" htmlFor="tr-base">{t('translationSettings.baseUrl')}</label>
                    <input id="tr-base" className="field" placeholder="https://api.openai.com/v1" value={baseUrl} spellCheck={false} onChange={e => setBaseUrl(e.target.value)} />
                </div>
            )}

            {keyStatus && (
                <div>
                    <label className="label block mb-1.5" htmlFor="tr-key">{provider === 'custom' ? t('translationSettings.apiKeyOptional') : t('translationSettings.apiKey')}</label>
                    <div className="flex gap-2">
                        <input
                            id="tr-key"
                            type="password"
                            className="field"
                            placeholder={keyStatus.saved ? t('translationSettings.savedKey', { hint: keyStatus.hint ?? '' }) : t('translationSettings.pasteKey')}
                            value={key}
                            autoComplete="off"
                            spellCheck={false}
                            onChange={e => setKey(e.target.value)}
                            onKeyDown={e => e.key === 'Enter' && key.trim() && saveKey(key.trim())}
                        />
                        <button className="btn btn-outline" onClick={() => saveKey(key.trim())} disabled={busy === 'key' || !key.trim()}>
                            {keyStatus.saved ? t('translationSettings.replace') : t('common.save')}
                        </button>
                        {keyStatus.saved && (
                            <button className="btn btn-ghost" onClick={() => saveKey('')} disabled={busy === 'key'}>{t('common.remove')}</button>
                        )}
                    </div>
                    <p className="text-[12px] faint mt-1.5">{t('translationSettings.keyStorage')}</p>
                </div>
            )}

            {isLlm && (
                <div>
                    <label className="label block mb-1.5" htmlFor="tr-model">{t('translationSettings.model')}</label>
                    <input
                        id="tr-model"
                        className="field"
                        placeholder={provider === 'custom' ? t('translationSettings.modelPlaceholder') : ''}
                        value={model}
                        spellCheck={false}
                        onChange={e => setModel(e.target.value)}
                        onKeyDown={e => e.key === 'Enter' && dirty && saveDetails()}
                    />
                </div>
            )}

            <div className="flex gap-2 items-center">
                {isLlm && (
                    <button className="btn btn-outline" onClick={saveDetails} disabled={busy === 'save' || !dirty}>{t('common.save')}</button>
                )}
                <button className="btn btn-ghost" onClick={test} disabled={busy === 'test' || dirty}>
                    {busy === 'test' && <Loader2 size={14} className="animate-spin" />}
                    {t('translationSettings.test')}
                </button>
            </div>

            {notice && (
                <div
                    className="flex items-start gap-2 text-[13px] px-3 py-2 rounded-md"
                    style={{
                        background: notice.type === 'ok' ? 'var(--accent-soft)' : 'var(--danger-soft)',
                        color: notice.type === 'ok' ? 'var(--accent)' : 'var(--danger)',
                    }}
                >
                    {notice.type === 'ok' ? <Check size={15} className="mt-px shrink-0" /> : <AlertCircle size={15} className="mt-px shrink-0" />}
                    <span className="break-words min-w-0">{notice.text}</span>
                </div>
            )}
        </div>
    );
}
