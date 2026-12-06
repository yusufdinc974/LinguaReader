import { useEffect, useRef, useState } from 'react';
import { Loader2, Volume2 } from 'lucide-react';
import { languageName, speak, wordLang } from '../lib/speech';
import { useT } from '../i18n';

interface Props {
    text: string;
    /** Language hints, best first: detected language, book language, saved word language. */
    langs?: (string | null | undefined)[];
    /** The sentence around `text`, to tell Japanese kanji from Chinese. */
    context?: string | null;
    size?: number;
    className?: string;
    /** Read aloud when `text` changes (reviews). */
    auto?: boolean;
    /** Keyboard shortcut shown in the tooltip; the caller handles the key. */
    shortcut?: string;
}

/** Event a SpeakButton listens for, so a keyboard shortcut can press it. */
export const SPEAK_EVENT = 'linguareader:speak';

/** Opens Settings at the pronunciation section. */
export const openPronunciationSettings = () => window.dispatchEvent(new CustomEvent('linguareader:open-settings', { detail: 'pronunciation' }));

/** A speaker button that reads `text` aloud, with a hint when no voice is installed. */
export default function SpeakButton({ text, langs = [], context, size = 15, className = '', auto = false, shortcut }: Props) {
    const t = useT();
    const [busy, setBusy] = useState(false);
    const [hint, setHint] = useState<string | null>(null);
    const lang = wordLang(text, context, ...langs);
    const ref = useRef<() => void>(() => { });

    const play = async () => {
        setBusy(true);
        setHint(null);
        const r = await speak(text, lang);
        setBusy(false);
        if (r.ok) return;
        if (r.reason === 'no-lang') setHint(t('speak.noLang'));
        else if (r.reason === 'no-voice') setHint(t('speak.noVoice', { language: languageName(r.lang ?? '') }));
        else setHint(r.message ? t('speak.failedWith', { error: r.message.replace(/^Error invoking remote method '[^']+': (Error: )?/, '') }) : t('speak.failed'));
    };
    ref.current = play;

    // Only the button that shows a shortcut answers it
    useEffect(() => {
        if (!shortcut) return;
        const onKey = () => ref.current();
        window.addEventListener(SPEAK_EVENT, onKey);
        return () => window.removeEventListener(SPEAK_EVENT, onKey);
    }, [shortcut]);

    useEffect(() => {
        if (auto && text) ref.current();
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [auto, text]);

    useEffect(() => {
        if (!hint) return;
        const timer = setTimeout(() => setHint(null), 6000);
        return () => clearTimeout(timer);
    }, [hint]);

    return (
        <span className="relative inline-flex">
            <button
                type="button"
                className={`icon-btn ${className}`}
                onClick={e => { e.stopPropagation(); play(); }}
                onMouseUp={e => e.stopPropagation()}
                title={shortcut ? t('speak.listenKey', { key: shortcut }) : t('speak.listen')}
                aria-label={t('speak.listen')}
            >
                {busy ? <Loader2 size={size} className="animate-spin" /> : <Volume2 size={size} />}
            </button>
            {hint && (
                <span className="popover absolute left-1/2 -translate-x-1/2 top-full mt-1.5 w-60 p-2.5 z-[130] text-[12.5px] leading-snug anim-in text-left" role="status">
                    {hint}{' '}
                    <button className="underline" style={{ color: 'var(--accent)' }} onClick={e => { e.stopPropagation(); openPronunciationSettings(); setHint(null); }}>
                        {t('speak.voiceSettings')}
                    </button>
                </span>
            )}
        </span>
    );
}
