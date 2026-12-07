import { useEffect, useState, type MouseEvent } from 'react';
import { useNavigate } from 'react-router-dom';
import { FolderOpen, FileText, ArrowRight, MoreHorizontal, Trash2 } from 'lucide-react';
import { ConfirmDialog } from '../components/Dialog';
import { useStore } from '../store/useStore';
import { displayName, getThumbnail } from '../lib/document';
import { useT, type Translator } from '../i18n';

interface RecentPdf {
    id: number;
    name: string;
    path: string;
    last_opened: string;
    last_page?: number | null;
    page_count?: number | null;
}

function relativeDate(t: Translator, iso: string) {
    const d = new Date(iso);
    const days = Math.floor((Date.now() - d.getTime()) / 86400000);
    if (days <= 0) return t('library.today');
    if (days === 1) return t('library.yesterday');
    if (days < 7) return t('library.daysAgo', { count: days });
    return d.toLocaleDateString(t.locale, { month: 'short', day: 'numeric', year: days > 300 ? 'numeric' : undefined });
}

function progressLabel(t: Translator, pdf: { name?: string; last_page?: number | null; page_count?: number | null }) {
    if (!pdf.page_count) return null;
    // EPUBs are read a chapter at a time
    const vars = { n: pdf.last_page ?? 1, total: pdf.page_count };
    return /\.epub$/i.test(pdf.name ?? '') ? t('library.chapterOf', vars) : t('library.pageOf', vars);
}

/** The "⋯" button on a Library card and its menu (also opened by right-clicking the card). */
function CardMenu({ open, onToggle, onRemove, className }: { open: boolean; onToggle: () => void; onRemove: () => void; className: string }) {
    const t = useT();
    return (
        <div className={`absolute z-10 ${className}`} data-popover>
            <button
                className={`icon-btn w-7 h-7 rounded-md transition-opacity ${open ? '' : 'opacity-0 group-hover:opacity-100 focus-visible:opacity-100'}`}
                style={{ background: 'var(--surface)', boxShadow: 'var(--shadow-sm)' }}
                onClick={onToggle}
                title={t('library.bookMenu')}
                aria-label={t('library.bookMenu')}
                aria-expanded={open}
            >
                <MoreHorizontal size={15} />
            </button>
            {open && (
                <div className="popover absolute right-0 top-full mt-1.5 w-52 p-1 anim-in">
                    <button className="menu-item flex items-center gap-2" style={{ color: 'var(--danger)' }} onClick={onRemove}>
                        <Trash2 size={14} /> {t('library.remove')}
                    </button>
                </div>
            )}
        </div>
    );
}

function Cover({ path, name }: { path: string; name: string }) {
    const [src, setSrc] = useState<string | null | undefined>(undefined);

    useEffect(() => {
        let alive = true;
        getThumbnail(path).then(url => alive && setSrc(url));
        return () => {
            alive = false;
        };
    }, [path]);

    return (
        <div
            className="aspect-[3/4] w-full rounded-[4px] overflow-hidden flex items-center justify-center transition-transform group-hover:-translate-y-0.5"
            style={{ background: 'var(--surface-2)', boxShadow: 'var(--shadow-page)' }}
        >
            {src ? (
                <img src={src} alt="" className="w-full h-full object-cover object-top bg-white" draggable={false} />
            ) : (
                <div className="flex flex-col items-center gap-2 px-4 text-center">
                    <FileText size={22} className="faint" strokeWidth={1.5} />
                    {src === null && <span className="serif text-[13px] muted line-clamp-3">{displayName(name)}</span>}
                </div>
            )}
        </div>
    );
}

export default function Library({ dueCount }: { dueCount: number }) {
    const t = useT();
    const navigate = useNavigate();
    const setCurrentPdf = useStore(s => s.setCurrentPdf);
    const [recent, setRecent] = useState<RecentPdf[] | null>(null);
    const [wordTotal, setWordTotal] = useState<number | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [menuFor, setMenuFor] = useState<string | null>(null);
    const [removing, setRemoving] = useState<RecentPdf | null>(null);
    const currentPdf = useStore(s => s.currentPdf);

    useEffect(() => {
        window.electronAPI.getRecentPdfs().then(setRecent).catch(() => setRecent([]));
        window.electronAPI.getStats().then(s => setWordTotal(s.totalWords)).catch(() => { });
    }, []);

    const openFile = async () => {
        const file = await window.electronAPI.openPdfDialog();
        if (!file) return;
        await window.electronAPI.addRecentPdf(file.name, file.path);
        setCurrentPdf(file);
        navigate('/reader');
    };

    const openRecent = async (pdf: RecentPdf) => {
        setError(null);
        const file = await window.electronAPI.openPdfByPath(pdf.path);
        if (!file) {
            setError(t('library.openFailed', { name: pdf.name }));
            return;
        }
        await window.electronAPI.addRecentPdf(file.name, file.path);
        setCurrentPdf(file);
        navigate('/reader');
    };

    const askRemove = (pdf: RecentPdf) => {
        setMenuFor(null);
        setRemoving(pdf);
    };

    const remove = async (pdf: RecentPdf) => {
        await window.electronAPI.removeRecentPdf(pdf.path);
        setRecent(r => (r ?? []).filter(p => p.path !== pdf.path));
        // Older books the list had no room for move up
        window.electronAPI.getRecentPdfs().then(setRecent).catch(() => { });
        // Don't offer it in the Reader any more either
        if (currentPdf?.path === pdf.path) setCurrentPdf(null);
    };

    const menuProps = (pdf: RecentPdf) => ({
        open: menuFor === pdf.path,
        onToggle: () => setMenuFor(m => (m === pdf.path ? null : pdf.path)),
        onRemove: () => askRemove(pdf),
    });

    const onContextMenu = (pdf: RecentPdf) => (e: MouseEvent) => {
        e.preventDefault();
        setMenuFor(pdf.path);
    };

    const [latest, ...rest] = recent ?? [];

    return (
        <div className="h-full overflow-auto" onMouseDown={e => {
            if (!(e.target as HTMLElement).closest('[data-popover]')) setMenuFor(null);
        }}>
            <div className="max-w-[1080px] mx-auto px-10 pt-10 pb-16">
                <header className="flex items-end justify-between gap-6 mb-8">
                    <div>
                        <h1 className="serif text-[30px] leading-tight font-semibold tracking-[-0.01em]">{t('library.title')}</h1>
                        <p className="muted mt-1 text-[13.5px]">
                            {wordTotal === null ? ' ' : wordTotal === 0
                                ? t('library.noWordsHint')
                                : t('library.savedWords', { count: wordTotal })}
                        </p>
                    </div>
                    <button className="btn btn-primary btn-lg" onClick={openFile}>
                        <FolderOpen size={16} />
                        {t('library.openFile')}
                    </button>
                </header>

                {dueCount > 0 && (
                    <button
                        onClick={() => navigate('/words', { state: { startReview: true } })}
                        className="w-full flex items-center justify-between gap-4 px-4 h-12 mb-8 rounded-lg border text-left transition-colors hover:bg-[var(--surface-2)]"
                        style={{ borderColor: 'var(--border)', background: 'var(--surface)' }}
                    >
                        <span className="flex items-center gap-3 text-[13.5px]">
                            <span className="dot" style={{ background: 'var(--accent)' }} />
                            <span>
                                {t.nodes('library.dueBanner', { count: dueCount, num: <strong className="font-semibold">{dueCount}</strong> })}
                            </span>
                        </span>
                        <span className="flex items-center gap-1 text-[13px] font-medium" style={{ color: 'var(--accent)' }}>
                            {t('library.reviewNow')} <ArrowRight size={15} />
                        </span>
                    </button>
                )}

                {error && (
                    <p className="mb-6 text-[13px] px-3 py-2 rounded-md" style={{ background: 'var(--danger-soft)', color: 'var(--danger)' }}>{error}</p>
                )}

                {recent === null ? null : recent.length === 0 ? (
                    <div className="mt-16 flex flex-col items-center text-center">
                        <div className="w-[120px] mb-6 opacity-80">
                            <div className="aspect-[3/4] rounded-[4px] border border-dashed flex items-center justify-center" style={{ borderColor: 'var(--border-strong)' }}>
                                <FileText size={26} className="faint" strokeWidth={1.5} />
                            </div>
                        </div>
                        <h2 className="serif text-[20px] font-semibold">{t('library.emptyTitle')}</h2>
                        <p className="muted mt-1.5 max-w-[340px]">{t('library.emptyBody')}</p>
                        <button className="btn btn-outline btn-lg mt-6" onClick={openFile}>
                            <FolderOpen size={16} />
                            {t('library.chooseFile')}
                        </button>
                    </div>
                ) : (
                    <>
                        {latest && (
                            <section className="mb-12">
                                <h2 className="label mb-3">{t('library.continueReading')}</h2>
                                <div className="group relative" onContextMenu={onContextMenu(latest)}>
                                <button
                                    onClick={() => openRecent(latest)}
                                    className="group w-full flex items-center gap-6 p-4 rounded-xl border text-left transition-colors hover:bg-[var(--surface-2)]"
                                    style={{ borderColor: 'var(--border)', background: 'var(--surface)' }}
                                >
                                    <div className="w-[84px] shrink-0">
                                        <Cover path={latest.path} name={latest.name} />
                                    </div>
                                    <div className="min-w-0 flex-1">
                                        <p className="serif text-[19px] font-semibold leading-snug truncate">{displayName(latest.name)}</p>
                                        <p className="faint text-[12.5px] mt-1">
                                            {progressLabel(t, latest) ? `${progressLabel(t, latest)} · ` : ''}{t('library.opened', { when: relativeDate(t, latest.last_opened).toLowerCase() })}
                                        </p>
                                        {latest.page_count ? (
                                            <div className="h-1 w-48 rounded-full mt-3 overflow-hidden" style={{ background: 'var(--surface-3)' }}>
                                                <div className="h-full rounded-full" style={{ width: `${Math.round(((latest.last_page ?? 1) / latest.page_count) * 100)}%`, background: 'var(--accent)' }} />
                                            </div>
                                        ) : null}
                                    </div>
                                    <span className="btn btn-outline shrink-0 mr-1">
                                        {(latest.last_page ?? 1) > 1 ? t('library.resume') : t('library.open')} <ArrowRight size={14} />
                                    </span>
                                </button>
                                <CardMenu {...menuProps(latest)} className="top-2 right-2" />
                                </div>
                            </section>
                        )}

                        {rest.length > 0 && (
                            <section>
                                <h2 className="label mb-4">{t('library.recent')}</h2>
                                <div className="grid gap-x-6 gap-y-8" style={{ gridTemplateColumns: 'repeat(auto-fill, minmax(140px, 1fr))' }}>
                                    {rest.slice(0, 15).map(pdf => (
                                        <div key={pdf.id} className="group relative min-w-0" onContextMenu={onContextMenu(pdf)}>
                                            <button onClick={() => openRecent(pdf)} className="text-left w-full min-w-0">
                                                <Cover path={pdf.path} name={pdf.name} />
                                                <p className="text-[13px] font-medium mt-3 leading-snug line-clamp-2">{displayName(pdf.name)}</p>
                                                <p className="text-[12px] faint mt-0.5">{progressLabel(t, pdf) ?? relativeDate(t, pdf.last_opened)}</p>
                                            </button>
                                            <CardMenu {...menuProps(pdf)} className="top-1.5 right-1.5" />
                                        </div>
                                    ))}
                                </div>
                            </section>
                        )}
                    </>
                )}
            </div>
            {removing && (
                <ConfirmDialog
                    title={t('library.removeTitle')}
                    message={t('library.removeMessage', { name: displayName(removing.name) })}
                    confirmLabel={t('library.removeConfirm')}
                    onConfirm={() => remove(removing)}
                    onClose={() => setRemoving(null)}
                />
            )}
        </div>
    );
}
