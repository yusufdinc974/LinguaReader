import { useEffect, useRef, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { FileUp } from 'lucide-react';
import { useStore } from '../store/useStore';
import { useT } from '../i18n';

const hasFiles = (e: DragEvent) => !!e.dataTransfer && Array.from(e.dataTransfer.types).includes('Files');

/** Open a book, comic or image by dragging it onto the window, from any page. */
export default function FileDrop() {
    const t = useT();
    const navigate = useNavigate();
    const setCurrentPdf = useStore(s => s.setCurrentPdf);
    const [over, setOver] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const depth = useRef(0);

    useEffect(() => {
        const enter = (e: DragEvent) => {
            if (!hasFiles(e)) return;
            e.preventDefault();
            depth.current += 1;
            setOver(true);
        };
        const overHandler = (e: DragEvent) => {
            if (!hasFiles(e)) return;
            e.preventDefault();
            if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy';
        };
        const leave = (e: DragEvent) => {
            if (!hasFiles(e)) return;
            depth.current = Math.max(0, depth.current - 1);
            if (depth.current === 0) setOver(false);
        };
        const drop = async (e: DragEvent) => {
            if (!hasFiles(e)) return;
            e.preventDefault();
            depth.current = 0;
            setOver(false);
            const file = e.dataTransfer?.files[0];
            if (!file) return;
            const result = await window.electronAPI.openDroppedFile(file);
            if ('error' in result) {
                setError(result.error === 'unsupported'
                    ? t('library.dropUnsupported', { name: file.name })
                    : t('library.openFailed', { name: file.name }));
                return;
            }
            setError(null);
            await window.electronAPI.addRecentPdf(result.name, result.path);
            setCurrentPdf(result);
            navigate('/reader');
        };
        window.addEventListener('dragenter', enter);
        window.addEventListener('dragover', overHandler);
        window.addEventListener('dragleave', leave);
        window.addEventListener('drop', drop);
        return () => {
            window.removeEventListener('dragenter', enter);
            window.removeEventListener('dragover', overHandler);
            window.removeEventListener('dragleave', leave);
            window.removeEventListener('drop', drop);
        };
    }, [t, navigate, setCurrentPdf]);

    useEffect(() => {
        if (!error) return;
        const id = setTimeout(() => setError(null), 6000);
        return () => clearTimeout(id);
    }, [error]);

    return (
        <>
            {over && (
                <div className="fixed inset-0 z-[200] p-4 pointer-events-none" style={{ background: 'rgba(0,0,0,0.25)' }}>
                    <div
                        className="h-full rounded-2xl border-2 border-dashed flex flex-col items-center justify-center gap-3"
                        style={{ borderColor: 'var(--accent)', background: 'var(--surface)', opacity: 0.96 }}
                    >
                        <FileUp size={34} strokeWidth={1.5} style={{ color: 'var(--accent)' }} />
                        <p className="serif text-[20px] font-semibold">{t('library.dropTitle')}</p>
                        <p className="muted text-[13px]">{t('library.dropHint')}</p>
                    </div>
                </div>
            )}
            {error && (
                <div
                    role="alert"
                    className="fixed bottom-5 left-1/2 -translate-x-1/2 z-[200] max-w-[480px] text-[13px] px-4 py-2.5 rounded-lg anim-in"
                    style={{ background: 'var(--danger-soft)', color: 'var(--danger)', boxShadow: 'var(--shadow-md)' }}
                    onClick={() => setError(null)}
                >
                    {error}
                </div>
            )}
        </>
    );
}
