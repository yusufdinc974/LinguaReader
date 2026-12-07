import { app, BrowserWindow, ipcMain, dialog, Menu, shell, net, IpcMainInvokeEvent } from 'electron';
import * as path from 'path';
import * as fs from 'fs';
import Database from 'better-sqlite3';
import { autoUpdater } from 'electron-updater';
import { SyncServer } from './sync_server';
import { wordKey, legacyKeys } from './wordKey';
import { setupOcr } from './ocrService';
import { setupTts } from './tts';
import { setupDictionary } from './dictionary';
import { configureSandbox, guardIpc, lockDownWebContents, makeAppUrlCheck, restrictRequests, FileGrants, filesFromArgv } from './security';
import { deeplKeyStatus, getSecret, isPlausibleApiKey, isPlausibleDeeplKey, portableSettings, PORTABLE_SETTINGS, RENDERER_SETTINGS, secretStatus, setDeeplKey, setSecret, type SecretName } from './secrets';
import { cleanApiKey, sanitizeConfig, translateMyMemory, translateWith, type FetchLike, type TranslationConfig } from './translation';
import { isNewerVersion } from './version';
import { parseBackup, type Backup } from './backup';
import { buildApkg, readApkg, guessFields, wordsFrom, ankiText, wordsCsv, type AnkiPackage, type FieldMap } from './anki';
import type { AnkiOpenResult } from './ankiTypes';

let mainWindow: BrowserWindow | null = null;
let db: Database.Database | null = null;
let syncServer: SyncServer | null = null;

const isDev = !app.isPackaged;
const DEV_URL = 'http://localhost:5173';

// Chromium sandbox on (falls back only on Linux systems that can't run it)
configureSandbox();
// Linux: Chromium only offers the system voices (speech-dispatcher) to Web Speech with this switch
if (process.platform === 'linux') app.commandLine.appendSwitch('enable-speech-dispatcher');

// Only the app's own page may load, navigate and call IPC handlers.
const isAppUrl = makeAppUrlCheck(path.join(__dirname, '../dist'), isDev ? DEV_URL : null);
guardIpc(isAppUrl);
lockDownWebContents(isAppUrl);

// Files the renderer is allowed to read (see FileGrants)
const fileGrants = new FileGrants();

function getDbPath(): string {
    const userDataPath = app.getPath('userData');
    return path.join(userDataPath, 'linguareader.db');
}

function initDatabase(): void {
    const dbPath = getDbPath();
    db = new Database(dbPath);

    // Register a custom unicode-aware lowercase function because SQLite's LOWER() is ASCII-only
    db.function('unicode_lower', (str: string) => {
        if (typeof str !== 'string') return str;
        return str.toLowerCase();
    });
    // The shared key linking words to word_familiarity rows (see wordKey.ts)
    db.function('word_key', { deterministic: true }, (str: string) => wordKey(str));

    // Create tables
    db.exec(`
    CREATE TABLE IF NOT EXISTS word_lists (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT NOT NULL,
      description TEXT,
      created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
    );

    CREATE TABLE IF NOT EXISTS words (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      word TEXT NOT NULL,
      translation TEXT NOT NULL,
      source_language TEXT NOT NULL,
      target_language TEXT NOT NULL,
      sentence_context TEXT,
      pdf_name TEXT,
      created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
      mastery_level INTEGER DEFAULT 0
    );

    CREATE TABLE IF NOT EXISTS word_list_items (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      word_list_id INTEGER NOT NULL,
      word_id INTEGER NOT NULL,
      added_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
      FOREIGN KEY (word_list_id) REFERENCES word_lists(id) ON DELETE CASCADE,
      FOREIGN KEY (word_id) REFERENCES words(id) ON DELETE CASCADE,
      UNIQUE(word_list_id, word_id)
    );

    CREATE TABLE IF NOT EXISTS quiz_results (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      word_list_id INTEGER NOT NULL,
      score INTEGER NOT NULL,
      total_questions INTEGER NOT NULL,
      quiz_type TEXT NOT NULL,
      completed_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
      FOREIGN KEY (word_list_id) REFERENCES word_lists(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS user_settings (
      key TEXT PRIMARY KEY,
      value TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS recent_pdfs (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT NOT NULL,
      path TEXT NOT NULL UNIQUE,
      last_opened TIMESTAMP DEFAULT CURRENT_TIMESTAMP
    );

    CREATE TABLE IF NOT EXISTS word_familiarity (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      word_lower TEXT NOT NULL UNIQUE,
      familiarity_level INTEGER DEFAULT 1,
      translation TEXT,
      easiness_factor REAL DEFAULT 2.5,
      interval INTEGER DEFAULT 0,
      repetitions INTEGER DEFAULT 0,
      next_review_date TEXT,
      last_review_date TEXT,
      updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
    );
  `);

    // Migration: Add SRS columns if they don't exist
    const tableInfo = db.prepare("PRAGMA table_info(word_familiarity)").all() as { name: string }[];
    const columns = tableInfo.map(c => c.name);

    if (!columns.includes('easiness_factor')) {
        db.prepare("ALTER TABLE word_familiarity ADD COLUMN easiness_factor REAL DEFAULT 2.5").run();
    }
    if (!columns.includes('interval')) {
        db.prepare("ALTER TABLE word_familiarity ADD COLUMN interval INTEGER DEFAULT 0").run();
    }
    if (!columns.includes('repetitions')) {
        db.prepare("ALTER TABLE word_familiarity ADD COLUMN repetitions INTEGER DEFAULT 0").run();
    }
    if (!columns.includes('next_review_date')) {
        db.prepare("ALTER TABLE word_familiarity ADD COLUMN next_review_date TEXT").run();
    }
    if (!columns.includes('last_review_date')) {
        db.prepare("ALTER TABLE word_familiarity ADD COLUMN last_review_date TEXT").run();
    }

    // Migration: reading position per PDF (bookmark)
    const pdfColumns = (db.prepare("PRAGMA table_info(recent_pdfs)").all() as { name: string }[]).map(c => c.name);
    if (!pdfColumns.includes('last_page')) db.prepare('ALTER TABLE recent_pdfs ADD COLUMN last_page INTEGER DEFAULT 1').run();
    if (!pdfColumns.includes('page_count')) db.prepare('ALTER TABLE recent_pdfs ADD COLUMN page_count INTEGER').run();

    // Migration: Add color column to word_lists
    const listTableInfo = db.prepare("PRAGMA table_info(word_lists)").all() as { name: string }[];
    const listColumns = listTableInfo.map(c => c.name);

    if (!listColumns.includes('color')) {
        db?.prepare("ALTER TABLE word_lists ADD COLUMN color TEXT").run();

        // Assign colors to existing lists - preset palette
        const listColors = [
            '#ef4444', '#f97316', '#eab308', '#22c55e', '#10b981',
            '#14b8a6', '#06b6d4', '#0ea5e9', '#3b82f6', '#6366f1',
            '#8b5cf6', '#a855f7', '#d946ef', '#ec4899', '#f43f5e'
        ];
        const existingLists = db?.prepare('SELECT id FROM word_lists ORDER BY id').all() as { id: number }[] || [];
        existingLists.forEach((list, index) => {
            const color = listColors[index % listColors.length];
            db?.prepare('UPDATE word_lists SET color = ? WHERE id = ?').run(color, list.id);
        });
        console.log(`Assigned colors to ${existingLists.length} existing lists`);
    }

    // FIX: Normalize any existing 0x colors (from previous mobile syncs)
    const malformedLists = db?.prepare("SELECT id, color FROM word_lists WHERE color LIKE '0x%'").all() as { id: number, color: string }[] || [];
    if (malformedLists.length > 0) {
        console.log(`Fixing ${malformedLists.length} lists with malformed color formats...`);
        const updateStmt = db?.prepare('UPDATE word_lists SET color = ? WHERE id = ?');
        for (const list of malformedLists) {
            if (list.color.length === 10) {
                const fixedColor = '#' + list.color.substring(4);
                updateStmt?.run(fixedColor, list.id);
            }
        }
    }

    // Fix any existing NULL next_review_date values - set to today so they appear as due
    const today = new Date().toISOString().split('T')[0];
    db.prepare(`
        UPDATE word_familiarity 
        SET next_review_date = ? 
        WHERE next_review_date IS NULL
    `).run(today);

    migrateFamiliarityKeys(db);

    // CLEANUP: Remove word_familiarity rows whose word is in no list.
    // Uses the same word_key() as every other query, so a saved word's
    // progress can no longer be mistaken for an orphan.
    const cleanupResult = db.prepare(`
        DELETE FROM word_familiarity
        WHERE word_lower NOT IN (
            SELECT word_key(w.word)
            FROM words w
            JOIN word_list_items wli ON w.id = wli.word_id
        )
    `).run();
    console.log(`Cleanup: Removed ${cleanupResult.changes} orphaned word_familiarity entries`);

    // Insert default settings if not exist
    const insertSetting = db.prepare('INSERT OR IGNORE INTO user_settings (key, value) VALUES (?, ?)');
    insertSetting.run('target_language', 'en');
    insertSetting.run('theme', 'dark');
}

type FamRow = { id: number; word_lower: string; repetitions: number | null; last_review_date: string | null; updated_at: string | null };

/** Which of two progress rows for the same word to keep. */
function moreProgress(a: FamRow, b: FamRow): FamRow {
    const ar = a.repetitions ?? 0;
    const br = b.repetitions ?? 0;
    if (ar !== br) return ar > br ? a : b;
    return (a.last_review_date ?? a.updated_at ?? '') >= (b.last_review_date ?? b.updated_at ?? '') ? a : b;
}

/**
 * One-time move of word_familiarity rows onto the shared word_key().
 * Earlier versions wrote keys four different ways, so some progress rows
 * were unreachable and the startup cleanup deleted others.
 */
export function migrateFamiliarityKeys(database: Database.Database) {
    const done = database.prepare("SELECT value FROM user_settings WHERE key = 'word_key_version'").get() as { value: string } | undefined;
    if (done?.value === '2') return;

    const getRow = database.prepare('SELECT * FROM word_familiarity WHERE word_lower = ?');
    const rename = database.prepare('UPDATE word_familiarity SET word_lower = ? WHERE id = ?');
    const remove = database.prepare('DELETE FROM word_familiarity WHERE id = ?');
    let moved = 0;
    let merged = 0;

    const run = database.transaction(() => {
        // 1. Words whose progress sits under an old-style key.
        const words = database.prepare('SELECT DISTINCT word FROM words').all() as { word: string }[];
        for (const { word } of words) {
            const target = wordKey(word);
            if (!target || getRow.get(target)) continue;
            for (const legacy of legacyKeys(word)) {
                if (!legacy || legacy === target) continue;
                const row = getRow.get(legacy) as FamRow | undefined;
                if (row) {
                    rename.run(target, row.id);
                    moved++;
                    break;
                }
            }
        }

        // 2. Any remaining row whose key isn't in canonical form.
        const rows = database.prepare('SELECT * FROM word_familiarity').all() as FamRow[];
        for (const row of rows) {
            const target = wordKey(row.word_lower);
            if (target === row.word_lower) continue;
            const existing = getRow.get(target) as FamRow | undefined;
            if (!existing) {
                rename.run(target, row.id);
                moved++;
            } else {
                const keep = moreProgress(existing, row);
                const drop = keep === existing ? row : existing;
                remove.run(drop.id);
                if (keep !== existing) rename.run(target, keep.id);
                merged++;
            }
        }

        database.prepare("INSERT OR REPLACE INTO user_settings (key, value) VALUES ('word_key_version', '2')").run();
    });
    run();
    console.log(`Migration: re-keyed ${moved} progress rows, merged ${merged} duplicates`);
}

/** Deletes words that are in no list, along with their progress. */
function deleteOrphanWords(database: Database.Database, onlyIds?: number[]) {
    const orphanQuery = `
        SELECT w.id, w.word FROM words w
        WHERE NOT EXISTS (SELECT 1 FROM word_list_items wli WHERE wli.word_id = w.id)`;
    const orphans = (onlyIds && onlyIds.length > 0
        ? database.prepare(`${orphanQuery} AND w.id IN (${onlyIds.map(() => '?').join(',')})`).all(...onlyIds)
        : database.prepare(orphanQuery).all()) as { id: number; word: string }[];
    const delFam = database.prepare('DELETE FROM word_familiarity WHERE word_lower = ?');
    const delWord = database.prepare('DELETE FROM words WHERE id = ?');
    const stillUsed = database.prepare('SELECT 1 FROM words WHERE id != ? AND word_key(word) = ? LIMIT 1');
    for (const o of orphans) {
        const key = wordKey(o.word);
        // Another word row with the same key still owns this progress
        if (!stillUsed.get(o.id, key)) delFam.run(key);
        delWord.run(o.id);
    }
}

// Explicitly set App Name for Linux WMClass
app.setName('LinguaReader');

// Explicitly set App User Model ID for Linux/Windows taskbar
if (process.platform === 'linux' || process.platform === 'win32') {
    app.setAppUserModelId('com.linguareader.app');
}

// Explicitly set Desktop Name for Wayland
if (process.platform === 'linux') {
    (app as any).setDesktopName('LinguaReader.desktop');
}

function createWindow(): void {
    // Get icon path - use resources path for packaged app
    const iconPath = isDev
        ? path.join(__dirname, '../icon.png')
        : path.join(process.resourcesPath, 'icon.png');

    mainWindow = new BrowserWindow({
        width: 1400,
        height: 900,
        minWidth: 1000,
        minHeight: 700,
        icon: iconPath,
        webPreferences: {
            preload: path.join(__dirname, 'preload.js'),
            contextIsolation: true,
            nodeIntegration: false,
            sandbox: true,
            webSecurity: true,
            webviewTag: false,
            navigateOnDragDrop: false,
        },
        titleBarStyle: 'hiddenInset',
        // macOS: a fixed spot for the window buttons, centred on the 48 px top bars.
        // The sidebar and the top bars leave room for them (html[data-platform="darwin"]).
        ...(process.platform === 'darwin' ? { trafficLightPosition: { x: 14, y: 18 } } : {}),
        backgroundColor: '#0f172a',
        show: false,
        autoHideMenuBar: true,
    });

    // Hide menu bar in production
    if (!isDev) {
        Menu.setApplicationMenu(null);
    }

    if (isDev) {
        mainWindow.loadURL(DEV_URL);
        mainWindow.webContents.openDevTools();
    } else {
        mainWindow.loadFile(path.join(__dirname, '../dist/index.html'));
    }

    mainWindow.once('ready-to-show', () => {
        mainWindow?.show();
    });

    mainWindow.on('closed', () => {
        mainWindow = null;
    });
}

// IPC Handlers
function setupIpcHandlers(): void {
    // File dialog: PDFs, EPUBs, images and comic archives
    // Start the open dialog in the folder of the last file opened (kept between launches)
    const lastFolder = () => {
        const v = (db?.prepare("SELECT value FROM user_settings WHERE key = 'last_open_folder'").get() as { value: string } | undefined)?.value;
        try {
            return v && fs.statSync(v).isDirectory() ? v : undefined;
        } catch {
            return undefined;
        }
    };
    const rememberFolder = (filePath: string) => {
        db?.prepare("INSERT OR REPLACE INTO user_settings (key, value) VALUES ('last_open_folder', ?)").run(path.dirname(filePath));
    };
    const readBook = (filePath: string) => {
        fileGrants.grant(filePath);
        rememberFolder(filePath);
        return {
            name: path.basename(filePath),
            path: filePath,
            data: fs.readFileSync(filePath).toString('base64'),
        };
    };

    ipcMain.handle('open-pdf-dialog', async () => {
        const result = await dialog.showOpenDialog({
            defaultPath: lastFolder(),
            properties: ['openFile'],
            filters: [
                { name: 'Books, comics and images', extensions: ['pdf', 'epub', 'cbz', 'zip', 'png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'avif'] },
                { name: 'PDF', extensions: ['pdf'] },
                { name: 'EPUB', extensions: ['epub'] },
                { name: 'Comics (CBZ)', extensions: ['cbz', 'zip'] },
                { name: 'Images', extensions: ['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'avif'] },
            ],
        });

        if (!result.canceled && result.filePaths.length > 0) {
            return readBook(result.filePaths[0]);
        }
        return null;
    });

    // A file dragged onto the window. The path comes from the preload
    // (webUtils.getPathForFile), so it is a file the user actually dropped.
    ipcMain.handle('open-dropped-file', (_, filePath: unknown) => {
        if (!FileGrants.isOpenable(filePath)) return { error: 'unsupported' };
        try {
            if (!fs.statSync(filePath).isFile()) return { error: 'unsupported' };
            return readBook(filePath);
        } catch {
            return { error: 'unreadable' };
        }
    });

    // Word Lists
    ipcMain.handle('get-word-lists', () => {
        return db?.prepare('SELECT * FROM word_lists ORDER BY created_at DESC').all() || [];
    });

    ipcMain.handle('create-word-list', (_, name: string, description: string, color?: string) => {
        // Assign a random color if not provided
        let finalColor = color;
        if (!finalColor) {
            const listColors = [
                '#ef4444', '#f97316', '#eab308', '#22c55e', '#10b981',
                '#14b8a6', '#06b6d4', '#0ea5e9', '#3b82f6', '#6366f1',
                '#8b5cf6', '#a855f7', '#d946ef', '#ec4899', '#f43f5e'
            ];
            finalColor = listColors[Math.floor(Math.random() * listColors.length)];
        }

        const result = db?.prepare('INSERT INTO word_lists (name, description, color) VALUES (?, ?, ?)').run(name, description, finalColor);
        return result?.lastInsertRowid;
    });

    ipcMain.handle('delete-word-list', (_, id: number) => {
        if (!db) return false;
        db.transaction(() => {
            const ids = (db!.prepare('SELECT word_id FROM word_list_items WHERE word_list_id = ?').all(id) as { word_id: number }[]).map(r => r.word_id);
            db!.prepare('DELETE FROM word_list_items WHERE word_list_id = ?').run(id);
            // Only words that were in no other list are deleted, with their progress.
            // Words shared with other lists keep their progress.
            deleteOrphanWords(db!, ids);
            db!.prepare('DELETE FROM word_lists WHERE id = ?').run(id);
        })();
        return true;
    });

    ipcMain.handle('update-word-list', (_, id: number, name: string, description: string) => {
        db?.prepare('UPDATE word_lists SET name = ?, description = ? WHERE id = ?').run(name, description, id);
        return true;
    });

    // Words
    ipcMain.handle('get-words-in-list', (_, listId: number) => {
        return db?.prepare(`
      SELECT w.*, wf.familiarity_level, wf.easiness_factor, wf.next_review_date
      FROM words w
      JOIN word_list_items wli ON w.id = wli.word_id
      LEFT JOIN word_familiarity wf ON wf.word_lower = word_key(w.word)
      WHERE wli.word_list_id = ?
      ORDER BY wli.added_at DESC
    `).all(listId) || [];
    });

    ipcMain.handle('get-all-words', () => {
        return db?.prepare(`
            SELECT w.*, wf.familiarity_level, wf.easiness_factor, wf.next_review_date
            FROM words w
            LEFT JOIN word_familiarity wf ON wf.word_lower = word_key(w.word)
            ORDER BY w.created_at DESC
        `).all() || [];
    });

    ipcMain.handle('add-word', (_, word: string, translation: string, sourceLang: string, targetLang: string, context: string, pdfName: string) => {
        // Check if word already exists (case-insensitive, unicode-aware)
        const sentence = typeof context === 'string' ? context.slice(0, 1000) : '';
        const existing = db?.prepare('SELECT id, sentence_context FROM words WHERE word_key(word) = ? LIMIT 1').get(wordKey(word)) as { id: number; sentence_context: string | null } | undefined;
        if (existing) {
            // Words saved before sentences were kept get one the next time they're saved
            if (sentence && !existing.sentence_context) {
                db?.prepare('UPDATE words SET sentence_context = ?, pdf_name = COALESCE(NULLIF(pdf_name, \'\'), ?) WHERE id = ?').run(sentence, pdfName, existing.id);
            }
            return existing.id;
        }

        const result = db?.prepare(`
      INSERT INTO words (word, translation, source_language, target_language, sentence_context, pdf_name)
      VALUES (?, ?, ?, ?, ?, ?)
    `).run(word, translation, sourceLang, targetLang, sentence, pdfName);
        return result?.lastInsertRowid;
    });

    ipcMain.handle('add-word-to-list', (_, wordId: number, listId: number) => {
        try {
            db?.prepare('INSERT INTO word_list_items (word_id, word_list_id) VALUES (?, ?)').run(wordId, listId);
            return true;
        } catch {
            return false; // Duplicate entry
        }
    });

    ipcMain.handle('remove-word-from-list', (_, wordId: number, listId: number) => {
        if (!db) return false;
        db.transaction(() => {
            db!.prepare('DELETE FROM word_list_items WHERE word_id = ? AND word_list_id = ?').run(wordId, listId);
            // Progress is only deleted if the word is now in no list at all
            deleteOrphanWords(db!, [wordId]);
        })();
        return true;
    });

    ipcMain.handle('move-word-to-list', (_, wordId: number, fromListId: number, toListId: number) => {
        try {
            // Check if word already exists in target list
            const existing = db?.prepare(
                'SELECT 1 FROM word_list_items WHERE word_id = ? AND word_list_id = ?'
            ).get(wordId, toListId);

            if (existing) {
                return { success: false, message: 'Word already exists in the target list' };
            }

            // Move the word: update the list reference (keeps familiarity data intact)
            db?.prepare(
                'UPDATE word_list_items SET word_list_id = ? WHERE word_id = ? AND word_list_id = ?'
            ).run(toListId, wordId, fromListId);

            return { success: true };
        } catch (error) {
            console.error('Failed to move word:', error);
            return { success: false, message: 'Failed to move word' };
        }
    });

    ipcMain.handle('update-word-mastery', (_, wordId: number, masteryLevel: number) => {
        db?.prepare('UPDATE words SET mastery_level = ? WHERE id = ?').run(masteryLevel, wordId);
        return true;
    });

    ipcMain.handle('delete-word', (_, id: number) => {
        // First get the word to find its normalized form
        const word = db?.prepare('SELECT word FROM words WHERE id = ?').get(id) as { word: string } | undefined;
        if (word) {
            db?.prepare('DELETE FROM word_familiarity WHERE word_lower = ?').run(wordKey(word.word));
        }
        db?.prepare('DELETE FROM words WHERE id = ?').run(id);
        return true;
    });

    ipcMain.handle('get-word-by-lower', (_, wordLower: string) => {
        return db?.prepare('SELECT id FROM words WHERE word_key(word) = ? LIMIT 1').get(wordKey(wordLower)) || null;
    });

    // Quiz Results
    ipcMain.handle('save-quiz-result', (_, listId: number, score: number, total: number, quizType: string) => {
        const result = db?.prepare(`
      INSERT INTO quiz_results (word_list_id, score, total_questions, quiz_type)
      VALUES (?, ?, ?, ?)
    `).run(listId, score, total, quizType);
        return result?.lastInsertRowid;
    });

    ipcMain.handle('get-quiz-results', (_, listId?: number) => {
        if (listId) {
            return db?.prepare('SELECT * FROM quiz_results WHERE word_list_id = ? ORDER BY completed_at DESC').all(listId) || [];
        }
        return db?.prepare('SELECT * FROM quiz_results ORDER BY completed_at DESC').all() || [];
    });

    // Stats
    ipcMain.handle('get-stats', () => {
        const totalWords = db?.prepare('SELECT COUNT(*) as count FROM words').get() as { count: number };
        const totalLists = db?.prepare('SELECT COUNT(*) as count FROM word_lists').get() as { count: number };
        const totalQuizzes = db?.prepare('SELECT COUNT(*) as count FROM quiz_results').get() as { count: number };
        const avgScore = db?.prepare('SELECT AVG(CAST(score AS FLOAT) / total_questions * 100) as avg FROM quiz_results').get() as { avg: number };
        const masteryDistribution = db?.prepare('SELECT mastery_level, COUNT(*) as count FROM words GROUP BY mastery_level').all() as { mastery_level: number; count: number }[];
        const recentQuizzes = db?.prepare(`
      SELECT qr.*, wl.name as list_name 
      FROM quiz_results qr 
      JOIN word_lists wl ON qr.word_list_id = wl.id 
      ORDER BY completed_at DESC LIMIT 10
    `).all();

        return {
            totalWords: totalWords?.count || 0,
            totalLists: totalLists?.count || 0,
            totalQuizzes: totalQuizzes?.count || 0,
            averageScore: avgScore?.avg || 0,
            masteryDistribution: masteryDistribution || [],
            recentQuizzes: recentQuizzes || [],
        };
    });

    // Settings
    // Only plain preferences; the DeepL key has its own handlers and never goes back to the page.
    ipcMain.handle('get-setting', (_, key: string) => {
        if (!RENDERER_SETTINGS.has(key)) return undefined;
        const result = db?.prepare('SELECT value FROM user_settings WHERE key = ?').get(key) as { value: string } | undefined;
        return result?.value;
    });

    ipcMain.handle('set-setting', (_, key: string, value: string) => {
        if (!RENDERER_SETTINGS.has(key) || typeof value !== 'string' || value.length > 1000) return false;
        db?.prepare('INSERT OR REPLACE INTO user_settings (key, value) VALUES (?, ?)').run(key, value);
        return true;
    });

    ipcMain.handle('get-deepl-key-status', () => (db ? deeplKeyStatus(db) : { saved: false, hint: '' }));

    ipcMain.handle('set-deepl-key', async (_, key: string) => {
        if (!db || !isPlausibleDeeplKey(key)) return false;
        await setDeeplKey(db, key);
        return true;
    });

    // Translation provider settings. Keys never go back to the page: only whether one is saved and its last 4 characters.
    const KEY_NAMES: Record<string, SecretName> = { deepl: 'deepl_api_key', gemini: 'gemini_api_key', deepseek: 'deepseek_api_key', custom: 'custom_api_key' };
    const readTranslationConfig = (): TranslationConfig => {
        const raw = (db?.prepare("SELECT value FROM user_settings WHERE key = 'translation_config'").get() as { value: string } | undefined)?.value;
        if (!raw) {
            // Before provider choice existed, a saved DeepL key meant "use DeepL"
            const hasDeepl = db?.prepare("SELECT 1 FROM user_settings WHERE key IN ('deepl_api_key', 'deepl_api_key_enc')").get();
            return sanitizeConfig({ provider: hasDeepl ? 'deepl' : 'mymemory' });
        }
        try {
            return sanitizeConfig(JSON.parse(raw));
        } catch {
            return sanitizeConfig(null);
        }
    };
    // net.fetch goes through Chromium's network stack, so it follows the system proxy (Node's fetch ignores it)
    const netFetch: FetchLike = (url, init) => net.fetch(url, init as RequestInit) as ReturnType<FetchLike>;
    const getProviderKey = async (p: keyof typeof KEY_NAMES) => (db ? getSecret(db, KEY_NAMES[p]) : null);

    ipcMain.handle('get-translation-settings', async () => {
        const keys: Record<string, { saved: boolean; hint: string }> = {};
        for (const [p, name] of Object.entries(KEY_NAMES)) keys[p] = db ? await secretStatus(db, name) : { saved: false, hint: '' };
        return { config: readTranslationConfig(), keys };
    });

    ipcMain.handle('set-translation-config', (_, config: unknown) => {
        if (!db) return false;
        const clean = sanitizeConfig({ ...readTranslationConfig(), ...(config && typeof config === 'object' ? config : {}) });
        db.prepare("INSERT OR REPLACE INTO user_settings (key, value) VALUES ('translation_config', ?)").run(JSON.stringify(clean));
        return true;
    });

    ipcMain.handle('set-provider-key', async (_, provider: string, rawKey: string): Promise<{ ok: boolean; error?: string }> => {
        const name = KEY_NAMES[provider];
        if (!db || !name || typeof rawKey !== 'string') return { ok: false, error: 'Invalid request.' };
        const key: string = cleanApiKey(rawKey);
        const plausible: boolean = isPlausibleApiKey(key) && (provider !== 'deepl' || isPlausibleDeeplKey(key));
        if (!plausible) {
            const bad = [...key].find(c => !/[\x21-\x7e]/.test(c));
            console.warn(`[secrets] Rejected ${provider} key: length ${key.length}${bad ? `, unexpected character U+${bad.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}` : ''}`);
            return { ok: false, error: bad ? `The key contains a character that API keys don't use (U+${bad.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}). Copy it again from the provider's site.` : "That doesn't look like this provider's key." };
        }
        try {
            await setSecret(db, name, key);
            return { ok: true };
        } catch (e) {
            console.error(`[secrets] Could not save the ${provider} key:`, e);
            return { ok: false, error: `Could not save the key: ${(e as Error)?.message ?? e}` };
        }
    });

    ipcMain.handle('translate-text', async (_, text: string, targetLang: string = 'en', opts?: { noFallback?: boolean }) => {
        if (typeof text !== 'string' || !text.trim() || text.length > 5000 || typeof targetLang !== 'string' || !/^[A-Za-z-]{2,8}$/.test(targetLang)) {
            throw new Error('Invalid translation request');
        }
        const config = readTranslationConfig();
        try {
            return await translateWith(netFetch, config, getProviderKey, text, targetLang);
        } catch (error) {
            console.error(`[translate] ${config.provider} failed:`, (error as Error).message);
            if (config.provider === 'mymemory' || opts?.noFallback) throw error;
            // Fall back to the free service so reading isn't blocked, and say why on the card
            try {
                const r = await translateMyMemory(netFetch, text, targetLang);
                return { ...r, source: `MyMemory (Free), because ${(error as Error).message}` };
            } catch (fallbackError) {
                console.error('[translate] MyMemory fallback failed:', (fallbackError as Error).message);
                throw error;
            }
        }
    });

    // Recent PDFs
    ipcMain.handle('get-recent-pdfs', () => {
        return db?.prepare('SELECT * FROM recent_pdfs ORDER BY last_opened DESC LIMIT 10').all() || [];
    });

    // Takes a book out of the Library. The file on disk and the saved words stay.
    ipcMain.handle('remove-recent-pdf', (_, pdfPath: unknown) => {
        if (typeof pdfPath !== 'string') return false;
        db?.prepare('DELETE FROM recent_pdfs WHERE path = ?').run(pdfPath);
        return true;
    });

    ipcMain.handle('add-recent-pdf', (_, name: string, pdfPath: string) => {
        if (!fileGrants.has(pdfPath) || typeof name !== 'string') return false;
        db?.prepare(`
            INSERT INTO recent_pdfs (name, path, last_opened) 
            VALUES (?, ?, CURRENT_TIMESTAMP)
            ON CONFLICT(path) DO UPDATE SET last_opened = CURRENT_TIMESTAMP, name = excluded.name
        `).run(name, pdfPath);
        return true;
    });

    // Reading position (bookmark) per PDF
    ipcMain.handle('get-pdf-progress', (_, pdfPath: string) => {
        return db?.prepare('SELECT last_page, page_count FROM recent_pdfs WHERE path = ?').get(pdfPath) || null;
    });

    ipcMain.handle('set-pdf-progress', (_, pdfPath: string, page: number, pageCount: number) => {
        if (!Number.isInteger(page) || page < 1) return false;
        db?.prepare('UPDATE recent_pdfs SET last_page = ?, page_count = ? WHERE path = ?').run(page, pageCount || null, pdfPath);
        return true;
    });

    ipcMain.handle('open-pdf-by-path', (_, pdfPath: string) => {
        try {
            // Only files the user opened (dialog, recent list, command line)
            if (!fileGrants.has(pdfPath)) {
                console.warn('[security] Refused to open a file the user did not choose');
                return null;
            }
            if (!fs.existsSync(pdfPath) || !fs.statSync(pdfPath).isFile()) {
                return null;
            }
            const fileBuffer = fs.readFileSync(pdfPath);
            return {
                name: path.basename(pdfPath),
                path: pdfPath,
                data: fileBuffer.toString('base64'),
            };
        } catch {
            return null;
        }
    });

    ipcMain.handle('get-last-pdf-path', () => {
        const result = db?.prepare('SELECT path FROM recent_pdfs ORDER BY last_opened DESC LIMIT 1').get() as { path: string } | undefined;
        return result?.path;
    });

    // Word Familiarity with SRS
    ipcMain.handle('get-word-familiarity', (_, wordLower: string) => {
        const result = db?.prepare('SELECT * FROM word_familiarity WHERE word_lower = ?').get(wordKey(wordLower));
        return result || null;
    });

    ipcMain.handle('set-word-familiarity', (_, rawKey: string, level: number, translation: string, ef: number = 2.5) => {
        const wordLower = wordKey(rawKey);
        // Saving a word that already has progress at the same level (e.g. adding
        // it to a second list) must not reset its review schedule.
        const current = db?.prepare('SELECT familiarity_level FROM word_familiarity WHERE word_lower = ?').get(wordLower) as { familiarity_level: number } | undefined;
        if (current && current.familiarity_level === level) return true;

        // Set initial SRS parameters based on familiarity level
        // Higher levels = user already knows the word = longer initial intervals
        let initialEF = ef;
        let initialInterval = 0;
        let initialRepetitions = 0;

        switch (level) {
            case 1: // Unknown - needs immediate review
                initialEF = 2.5;
                initialInterval = 0;
                initialRepetitions = 0;
                break;
            case 2: // Seen - review tomorrow
                initialEF = 2.5;
                initialInterval = 1;
                initialRepetitions = 1;
                break;
            case 3: // Learning - review in 3 days
                initialEF = 2.5;
                initialInterval = 3;
                initialRepetitions = 2;
                break;
            case 4: // Familiar - review in 7 days
                initialEF = 2.6;
                initialInterval = 7;
                initialRepetitions = 3;
                break;
            case 5: // Mastered - review in 14 days
                initialEF = 2.7;
                initialInterval = 14;
                initialRepetitions = 4;
                break;
        }

        // Calculate next review date based on interval
        const nextReview = new Date();
        nextReview.setDate(nextReview.getDate() + initialInterval);
        const nextReviewDate = nextReview.toISOString().split('T')[0];

        db?.prepare(`
            INSERT INTO word_familiarity (word_lower, familiarity_level, translation, easiness_factor, interval, repetitions, next_review_date, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
            ON CONFLICT(word_lower) DO UPDATE SET 
                familiarity_level = excluded.familiarity_level,
                translation = excluded.translation,
                easiness_factor = excluded.easiness_factor,
                interval = excluded.interval,
                repetitions = excluded.repetitions,
                next_review_date = excluded.next_review_date,
                updated_at = CURRENT_TIMESTAMP
        `).run(wordLower, level, translation, initialEF, initialInterval, initialRepetitions, nextReviewDate);
        return true;
    });

    ipcMain.handle('update-word-srs', (_, rawKey: string, ef: number, interval: number, repetitions: number, nextReviewDate: string, familiarityLevel: number) => {
        db?.prepare(`
            UPDATE word_familiarity SET 
                easiness_factor = ?,
                interval = ?,
                repetitions = ?,
                next_review_date = ?,
                last_review_date = CURRENT_TIMESTAMP,
                familiarity_level = ?,
                updated_at = CURRENT_TIMESTAMP
            WHERE word_lower = ?
        `).run(ef, interval, repetitions, nextReviewDate, familiarityLevel, wordKey(rawKey));
        return true;
    });
    ipcMain.handle('get-all-word-familiarity', () => {
        return db?.prepare('SELECT * FROM word_familiarity').all() || [];
    });

    // Get colors for words based on their lists (optionally filtered by list IDs)
    ipcMain.handle('get-word-colors', (_, listIds?: number[]) => {
        // Join words -> word_list_items -> word_lists to get colors
        // If word is in multiple lists, pick the color from the most recently created list
        // Use custom unicode_lower without stripping chars so Cyrillic and other scripts are preserved case-insensitively
        let query = `
            SELECT word_key(w.word) as word_lower, l.color, w.source_language
            FROM words w
            JOIN word_list_items wli ON w.id = wli.word_id
            JOIN word_lists l ON wli.word_list_id = l.id
        `;

        if (listIds && listIds.length > 0) {
            query += ` WHERE l.id IN (${listIds.map(() => '?').join(', ')})`;
            query += ` ORDER BY l.created_at DESC`;
            return db?.prepare(query).all(...listIds) || [];
        }

        query += ` ORDER BY l.created_at DESC`;
        return db?.prepare(query).all() || [];
    });

    ipcMain.handle('get-words-due-for-review', () => {
        // Use date-only string (YYYY-MM-DD) for comparison to avoid timestamp issues
        const today = new Date().toISOString().split('T')[0];
        return db?.prepare(`
            SELECT * FROM word_familiarity 
            WHERE next_review_date IS NULL OR DATE(next_review_date) <= DATE(?)
            ORDER BY next_review_date ASC
        `).all(today) || [];
    });

    // Get review schedule for stats page
    ipcMain.handle('get-review-schedule', () => {
        const today = new Date();
        today.setHours(0, 0, 0, 0);
        const todayStr = today.toISOString().split('T')[0];

        // Get all words with familiarity
        const allWords = db?.prepare('SELECT * FROM word_familiarity').all() || [];

        // Categorize by urgency
        let overdue = 0;
        let dueToday = 0;
        let dueSoon = 0; // 1-3 days
        let good = 0; // 4-7 days
        let mastered = 0; // 7+ days

        const upcomingDays: { [date: string]: number } = {};

        for (const word of allWords as Array<{ next_review_date: string | null }>) {
            if (!word.next_review_date) {
                // Words without a review date are due today
                dueToday++;
                // Also add to upcomingDays for "Today"
                upcomingDays[todayStr] = (upcomingDays[todayStr] || 0) + 1;
                continue;
            }

            const reviewDate = new Date(word.next_review_date);
            reviewDate.setHours(0, 0, 0, 0);
            const daysDiff = Math.floor((reviewDate.getTime() - today.getTime()) / (1000 * 60 * 60 * 24));

            if (daysDiff < 0) {
                overdue++;
                // Overdue words should also show on "Today" in the chart
                upcomingDays[todayStr] = (upcomingDays[todayStr] || 0) + 1;
            } else if (daysDiff === 0) {
                dueToday++;
                // Add to upcomingDays for today
                upcomingDays[todayStr] = (upcomingDays[todayStr] || 0) + 1;
            } else if (daysDiff <= 3) {
                dueSoon++;
                // Track in upcomingDays (1-3 days)
                const dateKey = word.next_review_date.split('T')[0];
                upcomingDays[dateKey] = (upcomingDays[dateKey] || 0) + 1;
            } else if (daysDiff <= 7) {
                good++;
                // Track in upcomingDays (4-7 days)
                const dateKey = word.next_review_date.split('T')[0];
                upcomingDays[dateKey] = (upcomingDays[dateKey] || 0) + 1;
            } else {
                mastered++;
                // Track in upcomingDays only for next 14 days
                if (daysDiff <= 14) {
                    const dateKey = word.next_review_date.split('T')[0];
                    upcomingDays[dateKey] = (upcomingDays[dateKey] || 0) + 1;
                }
            }
        }

        return {
            overdue,
            dueToday,
            dueSoon,
            good,
            mastered,
            totalWords: allWords.length,
            upcomingDays,
        };
    });

    // Export all data to JSON file
    ipcMain.handle('export-data', async () => {
        try {
            const result = await dialog.showSaveDialog({
                title: 'Export LinguaReader Data',
                defaultPath: `linguareader-backup-${new Date().toISOString().split('T')[0]}.json`,
                filters: [{ name: 'JSON Files', extensions: ['json'] }],
            });

            if (result.canceled || !result.filePath) {
                return { success: false, error: 'Export cancelled' };
            }

            // Collect all data
            const exportData = {
                version: 1,
                exportedAt: new Date().toISOString(),
                wordLists: db?.prepare('SELECT * FROM word_lists').all() || [],
                words: db?.prepare('SELECT * FROM words').all() || [],
                wordListItems: db?.prepare('SELECT * FROM word_list_items').all() || [],
                quizResults: db?.prepare('SELECT * FROM quiz_results').all() || [],
                userSettings: db ? portableSettings(db) : [],
                wordFamiliarity: db?.prepare('SELECT * FROM word_familiarity').all() || [],
            };

            fs.writeFileSync(result.filePath, JSON.stringify(exportData, null, 2), 'utf-8');
            return { success: true, path: result.filePath };
        } catch (error) {
            console.error('Export error:', error);
            return { success: false, error: String(error) };
        }
    });

    // Import data from JSON file
    ipcMain.handle('import-data', async () => {
        try {
            const result = await dialog.showOpenDialog({
                title: 'Import LinguaReader Data',
                filters: [
                    { name: 'LinguaReader backup or Anki deck', extensions: ['json', 'apkg', 'colpkg'] },
                    { name: 'All files', extensions: ['*'] },
                ],
                properties: ['openFile'],
            });

            if (result.canceled || result.filePaths.length === 0) {
                return { success: false, error: 'Import cancelled' };
            }
            // An Anki deck goes on to the Anki import on the Words page
            if (!/\.json$/i.test(result.filePaths[0])) {
                const anki = openAnkiFile(result.filePaths[0]);
                return anki.success ? { success: false, anki } : { success: false, error: anki.error };
            }

            const fileContent = fs.readFileSync(result.filePaths[0], 'utf-8');
            return await runImportTransaction(JSON.parse(fileContent));
        } catch (error) {
            console.error('Import error:', error);
            return { success: false, error: error instanceof SyntaxError ? 'The file is not valid JSON' : String((error as Error)?.message ?? error) };
        }
    });

    // --- Sync Server Handlers ---
    ipcMain.handle('start-sync-server', async () => {
        if (!mainWindow) return { success: false, error: 'Window not ready' };

        if (!syncServer) {
            syncServer = new SyncServer(mainWindow);
            syncServer.onStopped = () => { syncServer = null; };

            // Provide Data Export Logic
            syncServer.onGetExportData = async () => {
                return {
                    version: 1,
                    exportedAt: new Date().toISOString(),
                    wordLists: db?.prepare('SELECT * FROM word_lists').all() || [],
                    words: db?.prepare('SELECT * FROM words').all() || [],
                    wordListItems: db?.prepare('SELECT * FROM word_list_items').all() || [],
                    quizResults: db?.prepare('SELECT * FROM quiz_results').all() || [],
                    userSettings: db ? portableSettings(db) : [],
                    wordFamiliarity: db?.prepare('SELECT * FROM word_familiarity').all() || [],
                };
            };

            // Provide Data Import Logic
            syncServer.onImportData = async (importData: unknown) => {
                // Reuse the import logic from 'import-parsed-backup'
                const result = await runImportTransaction(importData);
                if (result.success) {
                    mainWindow?.webContents.send('data-updated');
                }
                return result;
            };
        }

        try {
            console.log('Starting sync server...');
            const info = await syncServer.start();
            console.log('Sync server started');
            return { success: true, info };
        } catch (e) {
            console.error('Failed to start sync server (Main Process):', e);
            // Check if e is Error object to get stack trace
            if (e instanceof Error) {
                console.error(e.stack);
            }
            return { success: false, error: String(e) };
        }
    });

    ipcMain.handle('stop-sync-server', () => {
        if (syncServer) {
            syncServer.stop();
            syncServer = null;
        }
        return { success: true };
    });

    // Helper for Import Logic (extracted from import-parsed-backup to be reusable)
    const runImportTransaction = async (raw: unknown) => {
        // Backups and phone uploads come from outside: check every field first
        let importData: Backup;
        try {
            importData = parseBackup(raw);
        } catch (e) {
            return { success: false, error: (e as Error).message };
        }

        const stats = { lists: 0, words: 0, familiarity: 0 };
        try {
            const transaction = db?.transaction(() => {
                // Map old list IDs to new list IDs
                const listIdMap = new Map<number, number>();

                // Import word lists - skip if name already exists
                for (const list of importData.wordLists) {
                    // parseBackup already turned phone colors (0xFFRRGGBB) into #RRGGBB
                    const color = list.color;

                    const existing = db?.prepare('SELECT id FROM word_lists WHERE name = ?').get(list.name) as { id: number } | undefined;
                    if (existing) {
                        listIdMap.set(list.id, existing.id);
                        // Update color if provided by remote
                        if (color) {
                            db?.prepare('UPDATE word_lists SET color = ? WHERE id = ?').run(color, existing.id);
                        }
                    } else {
                        const res = db?.prepare('INSERT INTO word_lists (name, description, color, created_at) VALUES (?, ?, ?, COALESCE(?, CURRENT_TIMESTAMP))').run(
                            list.name, list.description, color || null, list.created_at
                        );
                        listIdMap.set(list.id, res?.lastInsertRowid as number);
                        stats.lists++;
                    }
                }

                // Map old word IDs to new word IDs
                const wordIdMap = new Map<number, number>();

                // Import words - skip if same word+translation already exists
                for (const word of importData.words) {
                    const existing = db?.prepare('SELECT id FROM words WHERE word = ? AND translation = ?').get(word.word, word.translation) as { id: number } | undefined;
                    if (existing) {
                        wordIdMap.set(word.id, existing.id);
                    } else {
                        const res = db?.prepare('INSERT INTO words (word, translation, source_language, target_language, sentence_context, pdf_name, created_at, mastery_level) VALUES (?, ?, ?, ?, ?, ?, COALESCE(?, CURRENT_TIMESTAMP), ?)').run(
                            word.word, word.translation, word.source_language, word.target_language, word.sentence_context, word.pdf_name, word.created_at, word.mastery_level
                        );
                        wordIdMap.set(word.id, res?.lastInsertRowid as number);
                        stats.words++;
                    }
                }

                // Import word-list relationships
                for (const item of importData.wordListItems) {
                    const newListId = listIdMap.get(item.word_list_id);
                    const newWordId = wordIdMap.get(item.word_id);
                    if (newListId && newWordId) {
                        try {
                            db?.prepare('INSERT OR IGNORE INTO word_list_items (word_list_id, word_id) VALUES (?, ?)').run(newListId, newWordId);
                        } catch {
                            // Ignore duplicates
                        }
                    }
                }

                // Import word familiarity - update if exists, insert if not
                for (const fam of importData.wordFamiliarity) {
                    const existing = db?.prepare('SELECT id FROM word_familiarity WHERE word_lower = ?').get(wordKey(fam.word_lower));
                    if (!existing) {
                        db?.prepare('INSERT INTO word_familiarity (word_lower, familiarity_level, translation, easiness_factor, interval, repetitions, next_review_date, last_review_date, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)').run(
                            wordKey(fam.word_lower), fam.familiarity_level, fam.translation, fam.easiness_factor, fam.interval, fam.repetitions, fam.next_review_date, fam.last_review_date
                        );
                        stats.familiarity++;
                    }
                }

                // Import user settings - only if not already set
                for (const setting of importData.userSettings) {
                    // Never secrets or internal state (a backup or phone could carry anything here)
                    if (!PORTABLE_SETTINGS.has(setting.key)) continue;
                    db?.prepare('INSERT OR IGNORE INTO user_settings (key, value) VALUES (?, ?)').run(setting.key, setting.value);
                }
            });

            transaction?.();
            return { success: true, imported: stats };
        } catch (error) {
            console.error('Import helper error:', error);
            throw error;
        }
    };


    // Import already-parsed backup data (no file dialog)
    ipcMain.handle('import-parsed-backup', async (_, importData: any) => {
        try {
            return await runImportTransaction(importData);
        } catch (error) {
            console.error('Import parsed backup error:', error);
            return { success: false, error: String(error) };
        }
    });

    // Parse import file and return data for UI to handle
    ipcMain.handle('parse-import-file', async () => {
        try {
            const result = await dialog.showOpenDialog({
                title: 'Import Words',
                filters: [{ name: 'JSON Files', extensions: ['json'] }],
                properties: ['openFile'],
            });

            if (result.canceled || result.filePaths.length === 0) {
                return { success: false, cancelled: true };
            }

            const fileContent = fs.readFileSync(result.filePaths[0], 'utf-8');
            const importData = JSON.parse(fileContent);

            // Check if it's a full backup
            if (importData.version && importData.wordLists && importData.words) {
                return { success: true, type: 'full-backup', data: importData };
            }

            // Check if it's a words-only format
            if (importData.words && Array.isArray(importData.words)) {
                return {
                    success: true,
                    type: 'words-only',
                    listName: importData.listName || null,
                    listDescription: importData.listDescription || '',
                    words: importData.words,
                };
            }

            return { success: false, error: 'Unknown file format' };
        } catch (error) {
            console.error('Parse import error:', error);
            return { success: false, error: String(error) };
        }
    });

    // Import words to a specific list (for words-only imports)
    ipcMain.handle('import-words-to-list', async (_, listId: number, words: Array<{ word: string; translation: string; source_language?: string; target_language?: string }>) => {
        try {
            const stats = { words: 0, familiarity: 0 };

            const transaction = db?.transaction(() => {
                for (const wordData of words) {
                    // Check if word+translation already exists
                    const existing = db?.prepare('SELECT id FROM words WHERE word = ? AND translation = ?').get(wordData.word, wordData.translation) as { id: number } | undefined;

                    let wordId: number;
                    if (existing) {
                        wordId = existing.id;
                    } else {
                        const res = db?.prepare('INSERT INTO words (word, translation, source_language, target_language, sentence_context, pdf_name, created_at, mastery_level) VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, 0)').run(
                            wordData.word,
                            wordData.translation,
                            wordData.source_language || 'auto',
                            wordData.target_language || 'en',
                            '',
                            'imported'
                        );
                        wordId = res?.lastInsertRowid as number;
                        stats.words++;
                    }

                    // Add to list (ignore duplicates)
                    try {
                        db?.prepare('INSERT OR IGNORE INTO word_list_items (word_list_id, word_id) VALUES (?, ?)').run(listId, wordId);
                    } catch {
                        // Ignore
                    }

                    // Set initial familiarity (level 1 = unknown)
                    const wordLower = wordKey(wordData.word);
                    const existingFam = db?.prepare('SELECT id FROM word_familiarity WHERE word_lower = ?').get(wordLower);
                    if (!existingFam) {
                        const today = new Date().toISOString().split('T')[0];
                        db?.prepare('INSERT INTO word_familiarity (word_lower, familiarity_level, translation, easiness_factor, interval, repetitions, next_review_date, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)').run(
                            wordLower, 1, wordData.translation, 2.5, 0, 0, today
                        );
                        stats.familiarity++;
                    }
                }
            });

            transaction?.();

            return { success: true, imported: stats };
        } catch (error) {
            console.error('Import words error:', error);
            return { success: false, error: String(error) };
        }
    });

    // Export a single word list
    ipcMain.handle('export-list', async (_, listId: number, includeProgress: boolean) => {
        try {
            // Get list info
            const list = db?.prepare('SELECT * FROM word_lists WHERE id = ?').get(listId) as { name: string; description: string; color: string } | undefined;
            if (!list) {
                return { success: false, error: 'List not found' };
            }

            // Get words in this list
            const words = db?.prepare(`
                SELECT w.word, w.translation, w.source_language, w.target_language
                FROM words w
                JOIN word_list_items wli ON w.id = wli.word_id
                WHERE wli.word_list_id = ?
            `).all(listId) as Array<{ word: string; translation: string; source_language: string; target_language: string }> || [];

            let exportData: {
                listName: string;
                listDescription?: string;
                exportedAt?: string;
                words: Array<{
                    word: string;
                    translation: string;
                    source_language?: string;
                    target_language?: string;
                    familiarity_level?: number;
                    easiness_factor?: number;
                    interval?: number;
                    repetitions?: number;
                    next_review_date?: string | null;
                }>;
            };

            if (includeProgress) {
                // Include SRS data for each word
                const wordsWithProgress = words.map(w => {
                    const wordLower = wordKey(w.word);
                    const familiarity = db?.prepare('SELECT * FROM word_familiarity WHERE word_lower = ?').get(wordLower) as {
                        familiarity_level: number;
                        easiness_factor: number;
                        interval: number;
                        repetitions: number;
                        next_review_date: string | null;
                    } | undefined;

                    return {
                        word: w.word,
                        translation: w.translation,
                        source_language: w.source_language,
                        target_language: w.target_language,
                        familiarity_level: familiarity?.familiarity_level || 1,
                        easiness_factor: familiarity?.easiness_factor || 2.5,
                        interval: familiarity?.interval || 0,
                        repetitions: familiarity?.repetitions || 0,
                        next_review_date: familiarity?.next_review_date || null,
                    };
                });

                exportData = {
                    listName: list.name,
                    listDescription: list.description,
                    exportedAt: new Date().toISOString(),
                    words: wordsWithProgress,
                };
            } else {
                // Raw words only (for sharing)
                exportData = {
                    listName: list.name,
                    words: words.map(w => ({
                        word: w.word,
                        translation: w.translation,
                    })),
                };
            }

            // Show save dialog
            const fileName = includeProgress
                ? `${list.name.replace(/[^a-zA-Z0-9]/g, '_')}-with-progress.json`
                : `${list.name.replace(/[^a-zA-Z0-9]/g, '_')}.json`;

            const result = await dialog.showSaveDialog({
                title: `Export "${list.name}"`,
                defaultPath: fileName,
                filters: [{ name: 'JSON Files', extensions: ['json'] }],
            });

            if (result.canceled || !result.filePath) {
                return { success: false, error: 'Export cancelled' };
            }

            fs.writeFileSync(result.filePath, JSON.stringify(exportData, null, 2), 'utf-8');
            return { success: true, path: result.filePath, wordCount: words.length };
        } catch (error) {
            console.error('Export list error:', error);
            return { success: false, error: String(error) };
        }
    });

    // ---- Anki and CSV ----

    /** A list's words with their progress, for the Anki and CSV exports. */
    const exportRows = (listId: number) => db?.prepare(`
        SELECT w.word, w.translation, w.sentence_context, w.source_language, w.target_language, w.pdf_name, w.created_at,
               wf.familiarity_level, wf.easiness_factor, wf.interval, wf.repetitions, wf.next_review_date
        FROM words w
        JOIN word_list_items wli ON w.id = wli.word_id
        LEFT JOIN word_familiarity wf ON wf.word_lower = word_key(w.word)
        WHERE wli.word_list_id = ?
        ORDER BY wli.added_at
    `).all(listId) as Array<{
        word: string; translation: string; sentence_context: string | null; source_language: string; target_language: string;
        pdf_name: string | null; created_at: string; familiarity_level: number | null; easiness_factor: number | null;
        interval: number | null; repetitions: number | null; next_review_date: string | null;
    }> ?? [];

    const safeFileName = (name: string) => name.replace(/[\\/:*?"<>|\x00-\x1f]+/g, '_').trim() || 'words';

    ipcMain.handle('export-list-file', async (_, listId: number, format: 'apkg' | 'csv') => {
        try {
            if (!Number.isInteger(listId) || (format !== 'apkg' && format !== 'csv')) return { success: false, error: 'Invalid request' };
            const list = db?.prepare('SELECT name FROM word_lists WHERE id = ?').get(listId) as { name: string } | undefined;
            if (!list) return { success: false, error: 'List not found' };
            const rows = exportRows(listId);
            const apkg = format === 'apkg';
            const result = await dialog.showSaveDialog({
                title: apkg ? `Export "${list.name}" to Anki` : `Export "${list.name}" as CSV`,
                defaultPath: `${safeFileName(list.name)}.${apkg ? 'apkg' : 'csv'}`,
                filters: [apkg ? { name: 'Anki deck', extensions: ['apkg'] } : { name: 'CSV file', extensions: ['csv'] }],
            });
            if (result.canceled || !result.filePath) return { success: false, cancelled: true };
            if (apkg) {
                const file = buildApkg(list.name, rows.map(r => ({
                    word: r.word,
                    translation: r.translation,
                    sentence: r.sentence_context,
                    source: r.pdf_name && r.pdf_name !== 'imported' ? r.pdf_name.replace(/\.(pdf|epub|cbz|zip|png|jpe?g|webp|gif|bmp|avif)$/i, '') : '',
                    lang: r.source_language,
                    interval: r.interval,
                    easinessFactor: r.easiness_factor,
                    repetitions: r.repetitions,
                    nextReview: r.next_review_date,
                })));
                fs.writeFileSync(result.filePath, file);
            } else {
                fs.writeFileSync(result.filePath, wordsCsv(rows), 'utf-8');
            }
            return { success: true, path: result.filePath, wordCount: rows.length };
        } catch (error) {
            console.error('Export list file error:', error);
            return { success: false, error: String((error as Error)?.message ?? error) };
        }
    });

    // The deck being imported, between choosing the file and confirming
    let ankiPending: { pkg: AnkiPackage; file: string } | null = null;

    /** Reads a deck and keeps it for anki-import; the summary is for the import dialog. */
    function openAnkiFile(file: string): AnkiOpenResult {
        try {
            const pkg = readApkg(fs.readFileSync(file));
            if (pkg.notes.length === 0) return { success: false, error: 'This deck has no cards.' };
            ankiPending = { pkg, file };
            return {
                success: true,
                fileName: path.basename(file).replace(/(\.(apkg|colpkg|anki2|anki21|zip))+$/i, ''),
                decks: pkg.decks,
                noteTypes: pkg.noteTypes.map(t => {
                    const samples = pkg.notes.filter(n => n.noteType === t.id).slice(0, 20).map(n => n.fields);
                    return {
                        ...t,
                        guess: guessFields(t.fields, samples),
                        samples: samples.slice(0, 3).map(f => f.map(v => ankiText(v).slice(0, 160))),
                    };
                }),
                studied: pkg.notes.filter(n => n.card && n.card.type !== 0).length,
            };
        } catch (error) {
            console.error('Anki open error:', error);
            return { success: false, error: String((error as Error)?.message ?? error) };
        }
    }

    ipcMain.handle('anki-open', async () => {
        const result = await dialog.showOpenDialog({
            title: 'Import an Anki deck',
            filters: [{ name: 'Anki deck', extensions: ['apkg', 'colpkg', 'anki2', 'anki21', 'zip'] }, { name: 'All files', extensions: ['*'] }],
            properties: ['openFile'],
        });
        if (result.canceled || result.filePaths.length === 0) return { success: false, cancelled: true };
        return openAnkiFile(result.filePaths[0]);
    });

    ipcMain.handle('anki-import', (_, opts: { decks: number[] | null; maps: Record<number, FieldMap>; listId: number | null; listName: string; lang: string; keepProgress: boolean }) => {
        try {
            if (!ankiPending || !db) return { success: false, error: 'Choose the deck again.' };
            const int = (v: unknown) => Number.isInteger(v) ? (v as number) : null;
            const field = (v: unknown) => { const n = int(v); return n !== null && n >= -1 && n < 1000 ? n : -1; };
            if (!opts || typeof opts !== 'object' || !opts.maps || typeof opts.maps !== 'object') return { success: false, error: 'Invalid request' };
            const maps: Record<number, FieldMap> = {};
            for (const [k, m] of Object.entries(opts.maps)) {
                if (m && typeof m === 'object') maps[Number(k)] = { word: Math.max(0, field(m.word)), translation: field(m.translation), sentence: field(m.sentence) };
            }
            opts = {
                decks: Array.isArray(opts.decks) ? opts.decks.map(int).filter((d): d is number => d !== null) : null,
                maps,
                listId: int(opts.listId),
                listName: typeof opts.listName === 'string' ? opts.listName : '',
                lang: typeof opts.lang === 'string' && /^[a-z]{2,3}(-[A-Za-z0-9]+)?$|^auto$/.test(opts.lang) ? opts.lang : 'auto',
                keepProgress: opts.keepProgress === true,
            };
            const { pkg } = ankiPending;
            const words = wordsFrom(pkg, opts.maps, opts.decks, opts.keepProgress);
            if (words.length === 0) return { success: false, error: 'No words found in the chosen fields.' };
            const d = db;
            const stats = { added: 0, existing: 0, progress: 0, listId: 0 };
            const lang = opts.lang;
            d.transaction(() => {
                let listId = opts.listId;
                if (!listId || !d.prepare('SELECT 1 FROM word_lists WHERE id = ?').get(listId)) {
                    const colors = ['#c8553d', '#d08a3a', '#c9a83b', '#5f9a5a', '#3f8f84', '#4f7fb0', '#6c6fc2', '#9467b8', '#b65f8f'];
                    const n = (d.prepare('SELECT COUNT(*) AS n FROM word_lists').get() as { n: number }).n;
                    listId = Number(d.prepare('INSERT INTO word_lists (name, description, color) VALUES (?, ?, ?)').run(
                        (opts.listName || 'Anki').slice(0, 120), 'Imported from Anki', colors[n % colors.length],
                    ).lastInsertRowid);
                }
                stats.listId = listId;
                const findWord = d.prepare('SELECT id, sentence_context FROM words WHERE word_key(word) = ? LIMIT 1');
                const addWord = d.prepare("INSERT INTO words (word, translation, source_language, target_language, sentence_context, pdf_name) VALUES (?, ?, ?, 'auto', ?, ?)");
                const fillSentence = d.prepare('UPDATE words SET sentence_context = ? WHERE id = ?');
                const addItem = d.prepare('INSERT OR IGNORE INTO word_list_items (word_list_id, word_id) VALUES (?, ?)');
                const hasFam = d.prepare('SELECT 1 FROM word_familiarity WHERE word_lower = ?');
                const addFam = d.prepare(`INSERT INTO word_familiarity (word_lower, familiarity_level, translation, easiness_factor, interval, repetitions, next_review_date, updated_at)
                    VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)`);
                const today = new Date().toISOString().split('T')[0];
                for (const w of words) {
                    const key = wordKey(w.word);
                    const existing = findWord.get(key) as { id: number; sentence_context: string | null } | undefined;
                    let id: number;
                    if (existing) {
                        id = existing.id;
                        if (w.sentence && !existing.sentence_context) fillSentence.run(w.sentence, id);
                        stats.existing++;
                    } else {
                        id = Number(addWord.run(w.word, w.translation, lang, w.sentence, w.deck ? `Anki: ${w.deck}` : 'Anki').lastInsertRowid);
                        stats.added++;
                    }
                    addItem.run(listId, id);
                    // Progress already made in the app is kept
                    if (!hasFam.get(key)) {
                        const s = w.srs;
                        addFam.run(key, s?.level ?? 1, w.translation, s?.easinessFactor ?? 2.5, s?.interval ?? 0, s?.repetitions ?? 0, s?.nextReview ?? today);
                        if (s) stats.progress++;
                    }
                }
            })();
            ankiPending = null;
            return { success: true, ...stats };
        } catch (error) {
            console.error('Anki import error:', error);
            return { success: false, error: String((error as Error)?.message ?? error) };
        }
    });
}

app.whenReady().then(async () => {
    restrictRequests(isAppUrl, isDev ? DEV_URL : null);
    initDatabase();
    if (db) {
        // A key saved in plain text by an earlier version gets encrypted.
        const plain = db.prepare("SELECT value FROM user_settings WHERE key = 'deepl_api_key'").get() as { value: string } | undefined;
        if (plain?.value) await setDeeplKey(db, plain.value).catch(e => console.error('[secrets] Could not encrypt the DeepL key:', e));
        // Files the user opened before may be opened again.
        for (const r of db.prepare('SELECT path FROM recent_pdfs').all() as { path: string }[]) fileGrants.grant(r.path);
        // Files passed on the command line ("Open with") go into the library.
        for (const file of filesFromArgv(process.argv)) {
            fileGrants.grant(file);
            db.prepare(`
                INSERT INTO recent_pdfs (name, path, last_opened) VALUES (?, ?, CURRENT_TIMESTAMP)
                ON CONFLICT(path) DO UPDATE SET last_opened = CURRENT_TIMESTAMP
            `).run(path.basename(file), file);
        }
    }
    setupIpcHandlers();
    setupOcr(() => db);
    setupTts();
    setupDictionary();
    createWindow();

    // Setup auto-updater (only for Windows and Linux)
    if (process.platform !== 'darwin' && !isDev) {
        setupAutoUpdater();
    }

    app.on('activate', () => {
        if (BrowserWindow.getAllWindows().length === 0) {
            createWindow();
        }
    });
});

// Auto-updater setup
let silentUpdateCheck = false;

function setupAutoUpdater() {
    // Disable auto-download, we'll do it on user request
    autoUpdater.autoDownload = false;
    autoUpdater.autoInstallOnAppQuit = true;

    // Check for updates after a short delay. This background check stays
    // quiet when it fails (e.g. offline): only a check the user started
    // shows an error.
    setTimeout(() => {
        silentUpdateCheck = true;
        autoUpdater.checkForUpdates().catch(err => {
            console.error('Auto-update check failed:', err);
        }).finally(() => {
            silentUpdateCheck = false;
        });
    }, 5000);

    // Send update status to renderer
    autoUpdater.on('checking-for-update', () => {
        mainWindow?.webContents.send('update-status', { status: 'checking' });
    });

    autoUpdater.on('update-available', (info) => {
        mainWindow?.webContents.send('update-status', {
            status: 'available',
            version: info.version,
            releaseDate: info.releaseDate,
            releaseNotes: info.releaseNotes
        });
    });

    autoUpdater.on('update-not-available', () => {
        mainWindow?.webContents.send('update-status', { status: 'not-available' });
    });

    autoUpdater.on('download-progress', (progress) => {
        mainWindow?.webContents.send('update-status', {
            status: 'downloading',
            percent: progress.percent,
            bytesPerSecond: progress.bytesPerSecond,
            transferred: progress.transferred,
            total: progress.total
        });
    });

    autoUpdater.on('update-downloaded', () => {
        mainWindow?.webContents.send('update-status', { status: 'downloaded' });
    });

    autoUpdater.on('error', (err) => {
        if (silentUpdateCheck) return;
        mainWindow?.webContents.send('update-status', { status: 'error', message: err.message });
    });
}

// IPC handlers for auto-update
ipcMain.handle('check-for-updates', async () => {
    if (process.platform === 'darwin') {
        // macOS: Check GitHub API directly
        try {
            const response = await fetch('https://api.github.com/repos/yusufdinc974/LinguaReader/releases/latest');
            const release = await response.json() as { tag_name: string; html_url: string; published_at: string };
            const latestVersion = release.tag_name.replace('v', '');
            const currentVersion = app.getVersion();

            if (isNewerVersion(latestVersion, currentVersion)) {
                return {
                    hasUpdate: true,
                    version: latestVersion,
                    downloadUrl: release.html_url,
                    releaseDate: release.published_at
                };
            }
            return { hasUpdate: false };
        } catch (error) {
            console.error('Failed to check for updates:', error);
            return { hasUpdate: false, error: 'Failed to check' };
        }
    } else {
        // Windows/Linux: Use electron-updater
        try {
            const result = await autoUpdater.checkForUpdates();
            return {
                hasUpdate: !!result?.updateInfo?.version && isNewerVersion(result.updateInfo.version, app.getVersion()),
                version: result?.updateInfo?.version
            };
        } catch (error) {
            return { hasUpdate: false, error: 'Failed to check' };
        }
    }
});

ipcMain.handle('download-update', async () => {
    if (process.platform !== 'darwin') {
        autoUpdater.downloadUpdate();
        return true;
    }
    return false;
});

ipcMain.handle('install-update', () => {
    if (process.platform !== 'darwin') {
        autoUpdater.quitAndInstall();
    }
});

ipcMain.handle('open-release-page', () => {
    shell.openExternal('https://github.com/yusufdinc974/LinguaReader/releases/latest');
});

ipcMain.handle('get-app-version', () => {
    return app.getVersion();
});

app.on('window-all-closed', () => {
    if (process.platform !== 'darwin') {
        db?.close();
        app.quit();
    }
});
