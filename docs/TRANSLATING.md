# Translating LinguaReader

LinguaReader's menus, buttons and messages can be shown in other languages. Each language is one file in [`src/locales/`](../src/locales/):

| File | Language | Status |
|---|---|---|
| `en.json` | English | Source text |
| `zh-CN.json` | Simplified Chinese | First draft, needs a native speaker's review |

You don't need to know how to code to help. You only edit text inside a JSON file.

## Reviewing a translation

The Simplified Chinese file was drafted with AI. It is complete, but some phrases may sound stiff, too literal or not like a real app. Fixing those is the most useful thing you can do.

1. Open the app and pick your language in **Settings → Interface language**. Use it for a while: open a book, save a few words, do a review.
2. When something reads oddly, find it in the file (search for the text) and change it.
3. Open a pull request. You can edit the file right on GitHub: open [`src/locales/zh-CN.json`](../src/locales/zh-CN.json), click the pencil icon, make your changes and choose **Propose changes**. GitHub creates the fork and the pull request for you.

Small pull requests are fine. Fixing five phrases is already a real help.

## How the file works

```json
"library": {
  "title": "书库",
  "savedWords": "已保存 {count} 个单词",
  "openFailed": "无法打开“{name}”。文件可能已被移动或删除。"
}
```

- **Only change the text on the right.** The names on the left (`"title"`, `"savedWords"`) are how the app finds the text; keep them as they are.
- **Keep everything in `{curly braces}`** exactly as written, such as `{count}` or `{name}`. The app puts a number or a name there. You can move it anywhere in the sentence.
- **Plurals.** In `en.json` some entries have a `"one"` and an `"other"` form (`"1 word"`, `"2 words"`). Languages without plural forms, like Chinese, use one plain string. Languages with more forms can use the [CLDR plural categories](https://cldr.unicode.org/index/cldr-spec/plural-rules) your language has: `zero`, `one`, `two`, `few`, `many`, `other`.
- **Look at `en.json`** next to your file when you're not sure what a phrase is for. Keys are grouped by screen: `library`, `reader`, `words`, `review`, `settings` and so on.
- A key that is missing from your file shows in English, so the app never breaks. The tests list missing keys so they can be filled in.

### Words that appear often

Use the same word for the same thing everywhere. For Simplified Chinese the draft uses:

| English | 简体中文 |
|---|---|
| Library | 书库 |
| Reader | 阅读器 |
| Words | 单词 |
| list | 词单 |
| Review | 复习 |
| due (for review) | 待复习 / 到期 |
| Flashcards | 闪卡 |
| New · Seen · Learning · Familiar · Known | 新词 · 见过 · 学习中 · 熟悉 · 已掌握 |
| Text recognition (OCR) | 文字识别 |
| Focus mode | 专注模式 |

If you think a different word is better, change it everywhere and say why in the pull request.

## Adding a new language

1. Copy `src/locales/en.json` to a new file named with the language's code, such as `ja.json` or `pt-BR.json`, and translate the text.
2. Add it to `UI_LANGUAGES` in [`src/i18n/index.ts`](../src/i18n/index.ts), with the language's own name (`日本語`, `Português (Brasil)`), and import the file at the top.
3. If people with that system language should get it automatically, add a line to `matchLanguage()` in the same file.
4. Run `npm test`. It checks that the new file has every key and keeps every `{placeholder}`.

Open an issue first if you'd like to start a new language, so two people don't translate the same one.

## For developers

Interface text never goes straight into a component. Add it to `en.json`, then:

```tsx
const t = useT();
<h1>{t('library.title')}</h1>
<p>{t('library.savedWords', { count: n })}</p>
// with markup inside the sentence:
<p>{t.nodes('library.dueBanner', { count: n, num: <strong>{n}</strong> })}</p>
```

Keys are type-checked against `en.json`, so a typo is a type error. Outside React components, import `t` from `src/i18n` instead (it doesn't re-render on its own). For dates and numbers, pass `t.locale` to `toLocaleDateString` and `toLocaleString`. When you add or change English text, add the key to the other language files too if you can; otherwise it shows in English until someone translates it.
