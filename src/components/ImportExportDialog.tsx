import { useState } from 'react';
import { Download, Upload, Loader2 } from 'lucide-react';
import type { WordList } from '../types';
import type { AnkiOpenResult } from '../../electron/ankiTypes';
import Dialog from './Dialog';
import { useT } from '../i18n';

interface Props {
    lists: WordList[];
    /** The list shown on the Words page, picked first for export */
    selectedId: number | null;
    onClose: () => void;
    /** An Anki deck was opened: show the Anki import dialog */
    onAnki: (deck: AnkiOpenResult) => void;
    /** Something was imported */
    onImported: () => void;
    flash: (msg: string) => void;
}

/** Every way in and out of the app, in one place. */
export default function ImportExportDialog({ lists, selectedId, onClose, onAnki, onImported, flash }: Props) {
    const t = useT();
    const [listId, setListId] = useState<number | null>(selectedId ?? lists[0]?.id ?? null);
    const [busy, setBusy] = useState<string | null>(null);
    const [error, setError] = useState<string | null>(null);

    const run = async (key: string, fn: () => Promise<void>) => {
        setBusy(key);
        setError(null);
        try {
            await fn();
        } catch (e) {
            setError(String((e as Error)?.message ?? e));
        } finally {
            setBusy(null);
        }
    };

    const importAnki = () => run('anki', async () => {
        const r = await window.electronAPI.ankiOpen();
        if (r.success) onAnki(r);
        else if (r.error) setError(r.error);
    });

    const importBackup = () => run('backup', async () => {
        const r = await window.electronAPI.importData();
        if (r.anki) return onAnki(r.anki);
        if (r.success) {
            onImported();
            onClose();
            flash(t('io.imported', { count: r.imported?.words ?? 0, lists: t('io.listCount', { count: r.imported?.lists ?? 0 }) }));
        } else if (r.error && r.error !== 'Import cancelled') setError(r.error);
    });

    const exportAs = (format: 'apkg' | 'csv' | 'json' | 'json-progress') => run(format, async () => {
        if (!listId) return;
        const r = format === 'apkg' || format === 'csv'
            ? await window.electronAPI.exportListFile(listId, format)
            : await window.electronAPI.exportList(listId, format === 'json-progress');
        if (r.success) {
            onClose();
            flash(format === 'apkg' ? t('io.exportedAnki', { count: r.wordCount ?? 0 }) : t('io.exported', { count: r.wordCount ?? 0 }));
        } else if (r.error && r.error !== 'Export cancelled') setError(r.error);
    });

    const backup = () => run('full', async () => {
        const r = await window.electronAPI.exportData();
        if (r.success) {
            onClose();
            flash(t('io.backupSaved', { path: r.path ?? '' }));
        } else if (r.error) setError(r.error);
    });

    const Btn = ({ k, onClick, children, disabled }: { k: string; onClick: () => void; children: React.ReactNode; disabled?: boolean }) => (
        <button className="btn btn-outline justify-start" onClick={onClick} disabled={busy !== null || disabled}>
            {busy === k && <Loader2 size={14} className="animate-spin" />}
            {children}
        </button>
    );

    return (
        <Dialog title={t('settings.io')} width={460} onClose={onClose} footer={<button className="btn btn-ghost" onClick={onClose}>{t('common.close')}</button>}>
            <div className="grid gap-5">
                <section>
                    <p className="label mb-2 flex items-center gap-1.5"><Download size={13} /> {t('io.import')}</p>
                    <div className="grid grid-cols-2 gap-2">
                        <Btn k="anki" onClick={importAnki}>{t('io.ankiDeck')}</Btn>
                        <Btn k="backup" onClick={importBackup}>{t('io.lrFile')}</Btn>
                    </div>
                    <p className="text-[12px] faint mt-1.5">{t('io.importHint')}</p>
                </section>

                <section>
                    <p className="label mb-2 flex items-center gap-1.5"><Upload size={13} /> {t('io.exportList')}</p>
                    {lists.length === 0 ? (
                        <p className="text-[12.5px] faint">{t('io.noLists')}</p>
                    ) : (
                        <>
                            <select className="field mb-2" value={listId ?? ''} onChange={e => setListId(Number(e.target.value))} aria-label={t('io.listToExport')}>
                                {lists.map(l => <option key={l.id} value={l.id}>{l.name}</option>)}
                            </select>
                            <div className="grid grid-cols-2 gap-2">
                                <Btn k="apkg" onClick={() => exportAs('apkg')}>{t('io.ankiDeck')}</Btn>
                                <Btn k="csv" onClick={() => exportAs('csv')}>{t('io.csv')}</Btn>
                                <Btn k="json-progress" onClick={() => exportAs('json-progress')}>{t('io.jsonProgress')}</Btn>
                                <Btn k="json" onClick={() => exportAs('json')}>{t('io.jsonWords')}</Btn>
                            </div>
                            <p className="text-[12px] faint mt-1.5">{t('io.exportHint')}</p>
                        </>
                    )}
                </section>

                <section>
                    <p className="label mb-2">{t('io.backupTitle')}</p>
                    <Btn k="full" onClick={backup}>{t('io.backup')}</Btn>
                    <p className="text-[12px] faint mt-1.5">{t('io.backupHint')}</p>
                </section>

                {error && <p className="text-[13px]" style={{ color: 'var(--danger)' }}>{error}</p>}
            </div>
        </Dialog>
    );
}
