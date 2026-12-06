// Translation API keys (DeepL, Gemini, DeepSeek, custom): stored encrypted with the OS keychain where there is one,
// never sent to the renderer, never put in backups or phone sync.

import { safeStorage } from 'electron';
import type Database from 'better-sqlite3';

/** API keys for the translation providers. Each is stored encrypted under `<name>_enc`. */
export type SecretName = 'deepl_api_key' | 'gemini_api_key' | 'deepseek_api_key' | 'custom_api_key';
export const SECRET_NAMES: SecretName[] = ['deepl_api_key', 'gemini_api_key', 'deepseek_api_key', 'custom_api_key'];

/** Settings that may go into a backup or phone sync, and come back from one. */
export const PORTABLE_SETTINGS = new Set(['target_language', 'theme']);

/** Settings the renderer may read and write through get-setting/set-setting. */
export const RENDERER_SETTINGS = new Set(['target_language', 'theme']);

async function canEncrypt() {
    try {
        return await safeStorage.isAsyncEncryptionAvailable();
    } catch {
        return false;
    }
}

function get(db: Database.Database, key: string) {
    return (db.prepare('SELECT value FROM user_settings WHERE key = ?').get(key) as { value: string } | undefined)?.value;
}

export async function getSecret(db: Database.Database, name: SecretName): Promise<string | null> {
    const enc = get(db, `${name}_enc`);
    if (enc) {
        try {
            const { result, shouldReEncrypt } = await safeStorage.decryptStringAsync(Buffer.from(enc, 'base64'));
            if (shouldReEncrypt) await setSecret(db, name, result);
            return result;
        } catch (e) {
            console.error(`[secrets] Could not decrypt ${name}:`, (e as Error).message);
            return null;
        }
    }
    return get(db, name) || null;
}

export async function setSecret(db: Database.Database, name: SecretName, key: string) {
    // Encrypt first: better-sqlite3 transactions can't span an await.
    let encrypted: string | null = null;
    if (key && (await canEncrypt())) {
        try {
            encrypted = (await safeStorage.encryptStringAsync(key)).toString('base64');
        } catch (e) {
            // e.g. the macOS keychain refused access: keep the key usable, stored like on systems without a keychain
            console.error(`[secrets] Could not encrypt ${name}, storing it unencrypted:`, (e as Error)?.message ?? e);
        }
    }
    const del = db.prepare('DELETE FROM user_settings WHERE key IN (?, ?)');
    const put = db.prepare('INSERT OR REPLACE INTO user_settings (key, value) VALUES (?, ?)');
    db.transaction(() => {
        del.run(name, `${name}_enc`);
        if (!key) return;
        if (encrypted) put.run(`${name}_enc`, encrypted);
        else put.run(name, key);
    })();
}

/** Whether a key is saved, and its last 4 characters (never the key itself). */
export async function secretStatus(db: Database.Database, name: SecretName) {
    const key = await getSecret(db, name);
    return { saved: !!key, hint: key ? key.replace(/:fx$/, '').slice(-4) : '' };
}

/** API keys are printable ASCII without spaces; allow some slack in length. */
export function isPlausibleApiKey(key: unknown): key is string {
    return typeof key === 'string' && key.length <= 256 && /^[\x21-\x7e]*$/.test(key);
}

export const getDeeplKey = (db: Database.Database) => getSecret(db, 'deepl_api_key');
export const setDeeplKey = (db: Database.Database, key: string) => setSecret(db, 'deepl_api_key', key);

export const deeplKeyStatus = (db: Database.Database) => secretStatus(db, 'deepl_api_key');

/** A DeepL key is a UUID with an optional ":fx" suffix; allow some slack. */
export function isPlausibleDeeplKey(key: unknown): key is string {
    return typeof key === 'string' && key.length <= 128 && /^[A-Za-z0-9:_-]*$/.test(key);
}

/** user_settings rows that may leave this computer. */
export function portableSettings(db: Database.Database) {
    const rows = db.prepare('SELECT key, value FROM user_settings').all() as { key: string; value: string }[];
    return rows.filter(r => PORTABLE_SETTINGS.has(r.key));
}
