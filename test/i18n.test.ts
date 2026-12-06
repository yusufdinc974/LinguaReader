// Run with: npm test
// Checks that every interface translation matches the English source file.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';

const dir = new URL('../src/locales/', import.meta.url);
const load = (name: string) => JSON.parse(readFileSync(new URL(name, dir), 'utf8'));
const en = load('en.json');
const others = readdirSync(dir).filter(f => f.endsWith('.json') && f !== 'en.json');

type Leaf = string | Record<string, string>;
const isPlural = (v: unknown): v is Record<string, string> =>
    !!v && typeof v === 'object' && typeof (v as Record<string, unknown>).other === 'string';

/** Every key path with its value: plural objects count as one value. */
function leaves(obj: Record<string, unknown>, prefix = ''): Map<string, Leaf> {
    const out = new Map<string, Leaf>();
    for (const [k, v] of Object.entries(obj)) {
        const path = prefix + k;
        if (typeof v === 'string' || isPlural(v)) out.set(path, v as Leaf);
        else if (v && typeof v === 'object') for (const [p, x] of leaves(v as Record<string, unknown>, path + '.')) out.set(p, x);
        else throw new Error(`${path}: expected text`);
    }
    return out;
}

const placeholders = (v: Leaf) => {
    const texts = typeof v === 'string' ? [v] : Object.values(v);
    return [...new Set(texts.flatMap(s => [...s.matchAll(/\{(\w+)\}/g)].map(m => m[1])))].sort();
};

const enLeaves = leaves(en);

test('the English source has text for every key', () => {
    assert.ok(enLeaves.size > 300);
    for (const [k, v] of enLeaves) assert.ok(placeholders(v) !== null && (typeof v === 'string' ? v : v.other).trim(), k);
});

for (const file of others) {
    const tr = leaves(load(file));

    test(`${file}: no keys that English doesn't have`, () => {
        const extra = [...tr.keys()].filter(k => !enLeaves.has(k));
        assert.deepEqual(extra, []);
    });

    // Missing keys show in English, so they don't fail the tests: they're listed for translators
    test(`${file}: keys still in English`, t => {
        const missing = [...enLeaves.keys()].filter(k => !tr.has(k));
        if (missing.length) t.diagnostic(`${missing.length} not translated yet: ${missing.join(', ')}`);
    });

    test(`${file}: keeps the same {placeholders}`, () => {
        for (const [k, v] of tr) {
            const want = enLeaves.get(k);
            if (!want) continue;
            // A plural English entry may become one string ({count} can drop out of it, e.g. Chinese)
            const mine = placeholders(v).filter(p => p !== 'count');
            const theirs = placeholders(want).filter(p => p !== 'count');
            assert.deepEqual(mine, theirs, `${k} in ${file}`);
        }
    });
}
