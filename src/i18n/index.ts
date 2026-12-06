/**
 * Interface translations.
 *
 * Text lives in src/locales/<code>.json. English (en.json) is the source:
 * every key must exist there. Other languages may leave keys out; missing
 * ones fall back to English.
 *
 *   const t = useT();
 *   t('library.title')                         → "Library"
 *   t('library.savedWords', { count: 3 })      → "3 saved words"
 *
 * A value is either a string or, for text that changes with a number,
 * an object of plural forms ({ "one": "…", "other": "…" }) chosen by the
 * `count` variable. Placeholders look like {name}.
 */
import { create } from 'zustand';
import type { ReactNode } from 'react';
import { createElement, Fragment } from 'react';
import en from '../locales/en.json';
import zhCN from '../locales/zh-CN.json';
import { setLanguageNameLocale } from '../lib/speech';

type Tree = { [k: string]: string | Plural | Tree };
type Plural = { one?: string; other: string; zero?: string; two?: string; few?: string; many?: string };

/** Interface languages, in the order the setting lists them. `name` is the language's own name. */
export const UI_LANGUAGES = [
    { code: 'en', name: 'English', messages: en as Tree },
    { code: 'zh-CN', name: '简体中文', messages: zhCN as Tree },
] as const;

export type UiLanguage = (typeof UI_LANGUAGES)[number]['code'];
/** What the user picked in Settings: a language, or follow the system. */
export type UiLanguageSetting = UiLanguage | 'system';

// Dotted paths to every leaf of en.json, so a typo in a key is a type error.
type Leaves<T, P extends string = ''> = {
    [K in keyof T & string]: T[K] extends string
        ? `${P}${K}`
        : T[K] extends { other: string }
            ? `${P}${K}`
            : Leaves<T[K], `${P}${K}.`>;
}[keyof T & string];
export type MessageKey = Leaves<typeof en>;

const STORAGE_KEY = 'ui_language';

/** Best interface language for a list of BCP 47 tags (navigator.languages). */
export function matchLanguage(tags: readonly string[]): UiLanguage {
    for (const tag of tags) {
        const t = tag.toLowerCase();
        // Simplified Chinese for zh, zh-CN, zh-SG and zh-Hans; Traditional (TW, HK, Hant) isn't translated yet
        if (t === 'zh' || t.startsWith('zh-cn') || t.startsWith('zh-sg') || t.startsWith('zh-hans')) return 'zh-CN';
        if (t.startsWith('zh')) continue;
        if (t.startsWith('en')) return 'en';
    }
    return 'en';
}

function readSetting(): UiLanguageSetting {
    try {
        const v = localStorage.getItem(STORAGE_KEY);
        if (v && (v === 'system' || UI_LANGUAGES.some(l => l.code === v))) return v as UiLanguageSetting;
    } catch { /* no storage (tests) */ }
    return 'system';
}

function resolve(setting: UiLanguageSetting): UiLanguage {
    if (setting !== 'system') return setting;
    const tags = typeof navigator !== 'undefined' ? (navigator.languages?.length ? navigator.languages : [navigator.language]) : [];
    return matchLanguage(tags.filter(Boolean));
}

interface LocaleState {
    setting: UiLanguageSetting;
    locale: UiLanguage;
    setSetting: (s: UiLanguageSetting) => void;
}

function apply(locale: UiLanguage) {
    setLanguageNameLocale(locale);
    if (typeof document !== 'undefined') document.documentElement.lang = locale;
}

export const useLocaleStore = create<LocaleState>(set => {
    const setting = readSetting();
    const locale = resolve(setting);
    apply(locale);
    return {
        setting,
        locale,
        setSetting: s => {
            try { localStorage.setItem(STORAGE_KEY, s); } catch { /* ignore */ }
            const next = resolve(s);
            apply(next);
            set({ setting: s, locale: next });
        },
    };
});

function lookup(tree: Tree, key: string): string | Plural | undefined {
    let node: unknown = tree;
    for (const part of key.split('.')) {
        if (!node || typeof node !== 'object') return undefined;
        node = (node as Tree)[part];
    }
    if (typeof node === 'string') return node;
    if (node && typeof node === 'object' && typeof (node as Plural).other === 'string') return node as Plural;
    return undefined;
}

const pluralRules = new Map<string, Intl.PluralRules>();
function pick(value: string | Plural, locale: string, count: unknown): string {
    if (typeof value === 'string') return value;
    if (typeof count !== 'number') return value.other;
    let rules = pluralRules.get(locale);
    if (!rules) pluralRules.set(locale, rules = new Intl.PluralRules(locale));
    return value[rules.select(count) as keyof Plural] ?? value.other;
}

export type Vars = Record<string, string | number>;

/** The raw template for a key in a language, falling back to English, then to the key itself. */
export function template(locale: UiLanguage, key: MessageKey, count?: unknown): string {
    const own = UI_LANGUAGES.find(l => l.code === locale)!.messages;
    const value = lookup(own, key);
    if (value !== undefined) return pick(value, locale, count);
    const fallback = lookup(en as Tree, key);
    return fallback !== undefined ? pick(fallback, 'en', count) : key;
}

export function format(locale: UiLanguage, key: MessageKey, vars?: Vars): string {
    const text = template(locale, key, vars?.count);
    if (!vars) return text;
    return text.replace(/\{(\w+)\}/g, (m, name: string) => (name in vars ? String(vars[name]) : m));
}

/** Translate outside React (uses the current language). Inside components prefer useT(), which re-renders on change. */
export function t(key: MessageKey, vars?: Vars): string {
    return format(useLocaleStore.getState().locale, key, vars);
}

/**
 * Like t(), but placeholders may be React nodes, for text with markup in it:
 * tNodes('library.dueBanner', { count: n, num: <strong>{n}</strong> })
 */
export function formatNodes(locale: UiLanguage, key: MessageKey, vars: Record<string, ReactNode>): ReactNode {
    const text = template(locale, key, vars.count);
    const parts = text.split(/\{(\w+)\}/g);
    return createElement(Fragment, null, ...parts.map((p, i) => (i % 2 === 1 ? (p in vars ? vars[p] : `{${p}}`) : p)));
}

export interface Translator {
    (key: MessageKey, vars?: Vars): string;
    nodes: (key: MessageKey, vars: Record<string, ReactNode>) => ReactNode;
    locale: UiLanguage;
}

function makeTranslator(locale: UiLanguage): Translator {
    const fn = ((key: MessageKey, vars?: Vars) => format(locale, key, vars)) as Translator;
    fn.nodes = (key, vars) => formatNodes(locale, key, vars);
    fn.locale = locale;
    return fn;
}

const translators = new Map<UiLanguage, Translator>();
function translatorFor(locale: UiLanguage) {
    let tr = translators.get(locale);
    if (!tr) translators.set(locale, tr = makeTranslator(locale));
    return tr;
}

/** The translate function for the current interface language. Components re-render when it changes. */
export function useT(): Translator {
    return translatorFor(useLocaleStore(s => s.locale));
}

/** Current interface language, for Intl date and number formatting. */
export function currentLocale(): UiLanguage {
    return useLocaleStore.getState().locale;
}

/** Key for a familiarity level's name (1 New … 5 Known). */
export const levelKey = (level: number) => `levels.${level}` as MessageKey;

/** Space between two sentences: none in Chinese, where sentences end with a full-width mark. */
export const sentenceGap = (locale: UiLanguage) => (locale.startsWith('zh') ? '' : ' ');
