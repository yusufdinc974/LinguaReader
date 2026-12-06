import { useEffect, useState } from 'react';
import { BookText, ChevronDown } from 'lucide-react';
import type { DictEntry } from '../types';
import { languageName } from '../lib/speech';
import { openPronunciationSettings } from './SpeakButton';
import { useT, type MessageKey } from '../i18n';

let installedCache: Promise<string[]> | null = null;
/** Installed dictionary languages (refreshed when Settings changes them). */
export function installedDictionaries() {
    installedCache ??= window.electronAPI.dictStatus().catch(() => []);
    return installedCache;
}
export function forgetInstalledDictionaries() {
    installedCache = null;
}

/** Parts of speech with a name in the locale files (dict.pos.*); others show as the dictionary writes them. */
const POS = new Set(['noun', 'verb', 'adj', 'adv', 'prep', 'conj', 'pron', 'det', 'num', 'intj', 'name', 'phrase', 'particle', 'suffix', 'prefix', 'article', 'postp', 'character', 'symbol', 'abbrev', 'proverb', 'contraction']);

/** Definitions, examples and synonyms for `text`, from the offline dictionary of `lang`. */
export default function DictionaryPanel({ text, lang }: { text: string; lang: string | null }) {
    const t = useT();
    const [state, setState] = useState<{ status: 'loading' | 'missing' | 'none' | 'done'; entries: DictEntry[] }>({ status: 'loading', entries: [] });
    const [more, setMore] = useState(false);

    useEffect(() => {
        let alive = true;
        setMore(false);
        setState({ status: 'loading', entries: [] });
        (async () => {
            const have = await installedDictionaries();
            // Kanji words are written the same in Chinese and Japanese: try the other one too
            const langs = lang && /^\p{Script=Han}+$/u.test(text.trim()) && (lang === 'zh' || lang === 'ja') ? [lang, lang === 'zh' ? 'ja' : 'zh'] : lang ? [lang] : [];
            const usable = langs.filter(l => have.includes(l));
            if (usable.length === 0) {
                if (alive) setState({ status: 'missing', entries: [] });
                return;
            }
            let entries: DictEntry[] = [];
            for (const l of usable) {
                entries = (await window.electronAPI.dictLookup(l, text).catch(() => null)) ?? [];
                if (entries.length) break;
            }
            if (alive) setState({ status: entries.length ? 'done' : 'none', entries });
        })();
        return () => {
            alive = false;
        };
    }, [text, lang]);

    if (state.status === 'loading') return null;
    if (state.status === 'missing') {
        if (!lang) return null;
        return (
            <button className="mt-2 flex items-center gap-1.5 text-[12px] faint hover:underline" onClick={openPronunciationSettings}>
                <BookText size={12} /> {t('dict.get', { language: languageName(lang) })}
            </button>
        );
    }
    if (state.status === 'none') return <p className="mt-2 text-[12px] faint">{t('dict.notFound', { language: languageName(lang ?? '') })}</p>;

    // Short view: first entry, first 3 senses
    const entries = more ? state.entries : state.entries.slice(0, 1);
    const hidden = state.entries.length - 1 + Math.max(0, state.entries[0].senses.length - 3);
    return (
        <div className="mt-2.5 pt-2.5 border-t max-h-64 overflow-auto text-[13px] leading-snug" style={{ borderColor: 'var(--border)' }} aria-label={t('dict.label')}>
            {entries.map((e, i) => (
                <div key={i} className={i > 0 ? 'mt-3' : ''}>
                    <p className="text-[12px] faint">
                        {(i > 0 || e.word.toLowerCase() !== text.trim().toLowerCase()) && <span className="serif text-[13.5px] font-semibold" style={{ color: 'var(--text)' }}>{e.word} </span>}
                        <span className="italic">{POS.has(e.pos) ? t(`dict.pos.${e.pos}` as MessageKey) : e.pos}</span>
                        {e.ipa && <span> · {e.ipa}</span>}
                        {e.viaForm && e.viaForm !== 'form' && e.viaForm !== 'reading' && <span> · {t('dict.isForm', { word: text.trim(), form: e.viaForm })}</span>}
                    </p>
                    <ol className="mt-1 grid gap-1.5 list-decimal pl-5 marker:text-[11px] marker:text-[var(--text-3)]">
                        {(more ? e.senses : e.senses.slice(0, 3)).map((s, j) => (
                            <li key={j}>
                                {s.t && s.t.length > 0 && <span className="text-[11px] faint">({s.t.join(', ')}) </span>}
                                <span style={{ color: 'var(--text-2)' }}>{s.g}</span>
                                {more && s.e?.map((x, k) => (
                                    <span key={k} className="block mt-0.5 text-[12px]">
                                        <span className="serif italic">{x.x}</span>
                                        {x.tr && <span className="faint"> {x.tr}</span>}
                                    </span>
                                ))}
                                {s.y && s.y.length > 0 && <span className="block text-[11.5px] faint mt-0.5">≈ {s.y.join(', ')}</span>}
                            </li>
                        ))}
                    </ol>
                    {e.synonyms && e.synonyms.length > 0 && <p className="text-[11.5px] faint mt-1">{t('dict.synonyms', { list: e.synonyms.join(', ') })}</p>}
                    {e.antonyms && e.antonyms.length > 0 && <p className="text-[11.5px] faint mt-0.5">{t('dict.opposite', { list: e.antonyms.join(', ') })}</p>}
                </div>
            ))}
            {!more && (hidden > 0 || state.entries.some(e => e.senses.some(s => s.e?.length))) && (
                <button className="mt-1.5 text-[12px] flex items-center gap-0.5" style={{ color: 'var(--accent)' }} onClick={() => setMore(true)}>
                    {hidden > 0 ? t('dict.moreCount', { count: hidden }) : t('dict.more')} <ChevronDown size={12} />
                </button>
            )}
            {more && <p className="text-[10.5px] faint mt-2">{t('dict.source')}</p>}
        </div>
    );
}
