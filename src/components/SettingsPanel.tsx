import { useEffect, useState, type ReactNode } from 'react';
import { useNavigate } from 'react-router-dom';
import { X, Check, AlertCircle, Loader2 } from 'lucide-react';
import type { Theme } from '../lib/theme';
import PronunciationSettings from './PronunciationSettings';
import DictionarySettings from './DictionarySettings';
import TranslationSettings from './TranslationSettings';
import { UI_LANGUAGES, useLocaleStore, useT, type UiLanguageSetting } from '../i18n';

interface Props {
    open: boolean;
    onClose: () => void;
    theme: Theme;
    onThemeChange: (t: Theme) => void;
}

type SyncInfo = { ip: string; port: number; pin: string; qrDataURL: string };
type SyncStatus = { status: 'uploading' | 'downloading' | 'completed' | 'error' | 'stopped'; message: string };
type Notice = { type: 'ok' | 'error'; text: string } | null;

function Section({ title, description, children }: { title: string; description?: string; children: ReactNode }) {
    return (
        <section className="py-5 border-b last:border-b-0" style={{ borderColor: 'var(--border)' }}>
            <div className="flex gap-8">
                <div className="w-44 shrink-0">
                    <h3 className="text-[13px] font-semibold">{title}</h3>
                    {description && <p className="text-[12.5px] faint mt-1 leading-snug">{description}</p>}
                </div>
                <div className="flex-1 min-w-0">{children}</div>
            </div>
        </section>
    );
}

export default function SettingsPanel({ open, onClose, theme, onThemeChange }: Props) {
    const t = useT();
    const uiSetting = useLocaleStore(s => s.setting);
    const setUiSetting = useLocaleStore(s => s.setSetting);
    const navigate = useNavigate();
    const [notice, setNotice] = useState<Notice>(null);
    const [busy, setBusy] = useState<'export' | 'import' | 'sync' | null>(null);
    const [syncInfo, setSyncInfo] = useState<SyncInfo | null>(null);
    const [syncStatus, setSyncStatus] = useState<SyncStatus | null>(null);
    const [version, setVersion] = useState('');

    useEffect(() => {
        if (!open) return;
        window.electronAPI.getAppVersion().then(setVersion);
    }, [open]);

    useEffect(() => {
        if (!open) return;
        const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
        window.addEventListener('keydown', onKey);
        return () => window.removeEventListener('keydown', onKey);
    }, [open, onClose]);

    useEffect(() => {
        if (!syncInfo) {
            setSyncStatus(null);
            return;
        }
        const cleanup = window.electronAPI.onSyncStatus(status => {
            if (status.status === 'stopped') {
                // The desktop stopped pairing by itself (timed out, or too many wrong codes)
                setSyncInfo(null);
                flash({ type: 'error', text: status.message });
                return;
            }
            setSyncStatus(status);
            if (status.status === 'completed') {
                setTimeout(() => {
                    window.electronAPI.stopSyncServer();
                    setSyncInfo(null);
                }, 3000);
            }
        });
        return cleanup;
    }, [syncInfo]);

    // Stop the sync server if the panel closes while it's running
    useEffect(() => {
        if (!open && syncInfo) {
            window.electronAPI.stopSyncServer();
            setSyncInfo(null);
        }
    }, [open, syncInfo]);

    const flash = (n: Notice) => {
        setNotice(n);
        if (n?.type === 'ok') setTimeout(() => setNotice(null), 3500);
    };

    const toggleSync = async () => {
        if (syncInfo) {
            await window.electronAPI.stopSyncServer();
            setSyncInfo(null);
            return;
        }
        setBusy('sync');
        try {
            const r = await window.electronAPI.startSyncServer();
            if (r.success && r.info) setSyncInfo(r.info);
            else flash({ type: 'error', text: r.error || t('settings.syncFailed') });
        } catch {
            flash({ type: 'error', text: t('settings.syncFailed') });
        } finally {
            setBusy(null);
        }
    };

    if (!open) return null;

    return (
        <div className="fixed inset-0 z-[200] flex items-center justify-center p-6" role="dialog" aria-modal="true" aria-label={t('nav.settings')}>
            <div className="absolute inset-0" style={{ background: 'rgba(0,0,0,0.32)' }} onClick={onClose} />
            <div className="popover relative w-full max-w-[640px] max-h-[85vh] flex flex-col anim-in">
                <header className="flex items-center justify-between h-14 px-6 border-b shrink-0" style={{ borderColor: 'var(--border)' }}>
                    <h2 className="text-[15px] font-semibold">{t('nav.settings')}</h2>
                    <button className="icon-btn" onClick={onClose} aria-label={t('settings.close')}>
                        <X size={17} />
                    </button>
                </header>

                <div className="overflow-auto px-6">
                    {notice && (
                        <div
                            className="mt-4 flex items-start gap-2 text-[13px] px-3 py-2 rounded-md"
                            style={{
                                background: notice.type === 'ok' ? 'var(--accent-soft)' : 'var(--danger-soft)',
                                color: notice.type === 'ok' ? 'var(--accent)' : 'var(--danger)',
                            }}
                        >
                            {notice.type === 'ok' ? <Check size={15} className="mt-px shrink-0" /> : <AlertCircle size={15} className="mt-px shrink-0" />}
                            <span className="break-all">{notice.text}</span>
                        </div>
                    )}

                    <Section title={t('settings.appearance')}>
                        <div className="segmented">
                            <button data-active={theme === 'light'} onClick={() => onThemeChange('light')}>{t('settings.light')}</button>
                            <button data-active={theme === 'dark'} onClick={() => onThemeChange('dark')}>{t('settings.dark')}</button>
                        </div>
                    </Section>

                    <Section title={t('settings.uiLanguage')} description={t('settings.uiLanguageHint')}>
                        <select
                            className="field w-56"
                            value={uiSetting}
                            onChange={e => setUiSetting(e.target.value as UiLanguageSetting)}
                            aria-label={t('settings.uiLanguage')}
                        >
                            <option value="system">{t('settings.uiLanguageSystem')}</option>
                            {UI_LANGUAGES.map(l => <option key={l.code} value={l.code}>{l.name}</option>)}
                        </select>
                        {t.locale !== 'en' && (
                            <p className="text-[12px] faint mt-2">
                                {t('settings.uiLanguageHelp')}{' '}
                                <a className="underline" style={{ color: 'var(--accent)' }} href="https://github.com/yusufdinc974/LinguaReader/blob/main/docs/TRANSLATING.md" target="_blank" rel="noreferrer">
                                    {t('settings.uiLanguageHelpLink')}
                                </a>
                            </p>
                        )}
                    </Section>

                    <Section title={t('settings.translation')} description={t('settings.translationHint')}>
                        <TranslationSettings open={open} />
                    </Section>

                    <Section title={t('settings.pronunciation')} description={t('settings.pronunciationHint')}>
                        <PronunciationSettings />
                    </Section>

                    <Section title={t('settings.dictionaries')} description={t('settings.dictionariesHint')}>
                        <DictionarySettings />
                    </Section>

                    <Section title={t('settings.io')} description={t('settings.ioHint')}>
                        <button className="btn btn-outline" onClick={() => { onClose(); navigate('/words', { state: { importExport: true } }); }}>
                            {t('settings.openIo')}
                        </button>
                    </Section>

                    <Section title={t('settings.sync')} description={t('settings.syncHint')}>
                        {!syncInfo ? (
                            <button className="btn btn-outline" onClick={toggleSync} disabled={busy === 'sync'}>
                                {busy === 'sync' && <Loader2 size={14} className="animate-spin" />}
                                {t('settings.showCode')}
                            </button>
                        ) : (
                            <div className="flex gap-5 items-start">
                                <div className="p-2 rounded-md bg-white shrink-0" style={{ border: '1px solid var(--border)' }}>
                                    <img src={syncInfo.qrDataURL} alt={t('settings.qrAlt')} className="w-32 h-32 block" />
                                </div>
                                <div className="min-w-0 text-[13px]">
                                    <p className="muted">{t.nodes('settings.syncHow', { button: <strong className="font-medium" style={{ color: 'var(--text)' }}>{t('settings.syncButton')}</strong> })}</p>
                                    <p className="text-[12px] faint mt-2">{t('settings.codeExpiry')}</p>
                                    <p className="font-mono text-[12px] faint mt-1">{syncInfo.ip}:{syncInfo.port}</p>

                                    {syncStatus && (
                                        <p
                                            className="mt-3 flex items-center gap-1.5"
                                            style={{ color: syncStatus.status === 'error' ? 'var(--danger)' : syncStatus.status === 'completed' ? 'var(--ok)' : 'var(--text-2)' }}
                                        >
                                            {syncStatus.status === 'completed' ? <Check size={14} /> :
                                                syncStatus.status === 'error' ? <AlertCircle size={14} /> :
                                                    <Loader2 size={14} className="animate-spin" />}
                                            {syncStatus.message}
                                        </p>
                                    )}

                                    <button className="btn btn-ghost mt-3 -ml-3" onClick={toggleSync}>
                                        {syncStatus?.status === 'completed' ? t('common.done') : t('settings.stop')}
                                    </button>
                                </div>
                            </div>
                        )}
                    </Section>

                    <Section title={t('settings.about')}>
                        <p className="text-[13px] muted">LinguaReader {version && `v${version}`}</p>
                    </Section>
                </div>
            </div>
        </div>
    );
}
