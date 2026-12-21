// window.electronAPI for the Tauri build. The screens call the same API in both
// builds; here each call goes to a Rust command (src-tauri/src/commands.rs).
// Features not ported to Rust yet answer as "not available", so their settings
// stay hidden or say so instead of failing.

import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWebview } from '@tauri-apps/api/webview';

type BookFile = { name: string; path: string; data: string; bytes?: Uint8Array };

const platform = /Windows/i.test(navigator.userAgent) ? 'win32' : /Mac/i.test(navigator.userAgent) ? 'darwin' : 'linux';

/** Rust command errors arrive as strings; the screens expect Error objects. */
async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
    try {
        return await invoke<T>(cmd, args);
    } catch (e) {
        throw e instanceof Error ? e : new Error(String(e));
    }
}

/** Reads a file the user opened. The bytes come over as binary, not base64. */
async function withBytes(info: { name: string; path: string } | null): Promise<BookFile | null> {
    if (!info) return null;
    try {
        const buf = await invoke<ArrayBuffer>('read_book', { path: info.path });
        return { ...info, data: '', bytes: new Uint8Array(buf) };
    } catch {
        return null;
    }
}

// Drag and drop: the window reports dropped files with their paths. The page's
// drop handler (FileDrop) listens for DOM drag events, so pass them on as such.
const droppedPaths = new WeakMap<File, string>();
function fileTransfer(paths: string[]) {
    const dt = new DataTransfer();
    for (const p of paths.slice(0, 1)) {
        const file = new File([], p.split(/[\\/]/).pop() || p);
        droppedPaths.set(file, p);
        dt.items.add(file);
    }
    return dt;
}
function fire(type: string, dataTransfer: DataTransfer) {
    window.dispatchEvent(new DragEvent(type, { dataTransfer, bubbles: true, cancelable: true }));
}
let dragging: DataTransfer | null = null;
void getCurrentWebview().onDragDropEvent(({ payload }) => {
    if (payload.type === 'enter') {
        dragging = fileTransfer(payload.paths);
        fire('dragenter', dragging);
    } else if (payload.type === 'over') {
        if (dragging) fire('dragover', dragging);
    } else if (payload.type === 'leave') {
        if (dragging) fire('dragleave', dragging);
        dragging = null;
    } else if (payload.type === 'drop') {
        fire('drop', fileTransfer(payload.paths));
        dragging = null;
    }
});


/** An event from the Rust side; returns the function that stops listening. */
function subscribe<T>(event: string, callback: (payload: T) => void) {
    const off = listen<T>(event, e => callback(e.payload));
    return () => void off.then(f => f());
}

const api = {
    platform,

    // Files
    openPdfDialog: async () => withBytes(await call<{ name: string; path: string } | null>('open_pdf_dialog')),
    openDroppedFile: async (file: File) => {
        const path = droppedPaths.get(file);
        if (!path) return { error: 'unsupported' as const };
        const r = await call<{ name: string; path: string } | { error: 'unsupported' | 'unreadable' }>('open_dropped_file', { path });
        if ('error' in r) return r;
        return (await withBytes(r)) ?? { error: 'unreadable' as const };
    },
    openPdfByPath: async (path: string) => withBytes(await call<{ name: string; path: string } | null>('open_pdf_by_path', { path })),

    // Word lists
    getWordLists: () => call('get_word_lists'),
    createWordList: (name: string, description: string, color?: string) => call<number>('create_word_list', { name, description, color }),
    deleteWordList: (id: number) => call<boolean>('delete_word_list', { id }),
    updateWordList: (id: number, name: string, description: string) => call<boolean>('update_word_list', { id, name, description }),

    // Words
    getWordsInList: (listId: number) => call('get_words_in_list', { listId }),
    getAllWords: () => call('get_all_words'),
    addWord: (word: string, translation: string, sourceLang: string, targetLang: string, context: string, pdfName: string) =>
        call<number>('add_word', { word, translation, sourceLang, targetLang, context, pdfName }),
    addWordToList: (wordId: number, listId: number) => call<boolean>('add_word_to_list', { wordId, listId }),
    removeWordFromList: (wordId: number, listId: number) => call<boolean>('remove_word_from_list', { wordId, listId }),
    moveWordToList: (wordId: number, fromListId: number, toListId: number) => call('move_word_to_list', { wordId, fromListId, toListId }),
    updateWordMastery: (wordId: number, masteryLevel: number) => call<boolean>('update_word_mastery', { wordId, masteryLevel }),
    deleteWord: (id: number) => call<boolean>('delete_word', { id }),
    getWordByLower: (wordLower: string) => call('get_word_by_lower', { wordLower }),

    // Quiz and stats
    saveQuizResult: (listId: number, score: number, total: number, quizType: string) => call<number>('save_quiz_result', { listId, score, total, quizType }),
    getQuizResults: (listId?: number) => call('get_quiz_results', { listId }),
    getStats: () => call('get_stats'),

    // Settings
    getSetting: async (key: string) => (await call<string | null>('get_setting', { key })) ?? undefined,
    setSetting: (key: string, value: string) => call<boolean>('set_setting', { key, value }),
    getDeeplKeyStatus: () => call('get_deepl_key_status'),
    setDeeplKey: (key: string) => call<boolean>('set_deepl_key', { key }),

    // Translation
    translateText: (text: string, targetLang?: string, opts?: { noFallback?: boolean }) => call('translate_text', { text, targetLang, opts }),
    getTranslationSettings: () => call('get_translation_settings'),
    setTranslationConfig: (config: unknown) => call<boolean>('set_translation_config', { config }),
    setProviderKey: (provider: string, key: string) => call('set_provider_key', { provider, key }),

    // Library
    getRecentPdfs: () => call('get_recent_pdfs'),
    addRecentPdf: (name: string, path: string) => call<boolean>('add_recent_pdf', { name, path }),
    removeRecentPdf: (path: string) => call<boolean>('remove_recent_pdf', { path }),
    getLastPdfPath: async () => (await call<string | null>('get_last_pdf_path')) ?? undefined,
    getPdfProgress: (path: string) => call('get_pdf_progress', { path }),
    setPdfProgress: (path: string, page: number, pageCount: number) => call<boolean>('set_pdf_progress', { path, page, pageCount }),

    // Review progress
    getWordFamiliarity: (wordLower: string) => call('get_word_familiarity', { wordLower }),
    setWordFamiliarity: (wordLower: string, level: number, translation: string, ef?: number) => call<boolean>('set_word_familiarity', { wordLower, level, translation, ef }),
    updateWordSRS: (wordLower: string, ef: number, interval: number, repetitions: number, nextReviewDate: string, familiarityLevel: number) =>
        call<boolean>('update_word_srs', { wordLower, ef, interval, repetitions, nextReviewDate, familiarityLevel }),
    getAllWordFamiliarity: () => call('get_all_word_familiarity'),
    getWordsDueForReview: () => call('get_words_due_for_review'),
    getReviewSchedule: () => call('get_review_schedule'),
    getWordColors: (listIds?: number[]) => call('get_word_colors', { listIds }),

    // Import / export
    exportData: () => call('export_data'),
    importData: () => call('import_data'),
    importParsedBackup: (data: unknown) => call('import_parsed_backup', { data }),
    parseImportFile: () => call('parse_import_file'),
    importWordsToList: (listId: number, words: unknown[]) => call('import_words_to_list', { listId, words }),
    exportList: (listId: number, includeProgress: boolean) => call('export_list', { listId, includeProgress }),
    exportListFile: (listId: number, format: 'apkg' | 'csv') => call('export_list_file', { listId, format }),
    ankiOpen: () => call('anki_open'),
    ankiImport: (opts: unknown) => call('anki_import', { opts }),

    // Text recognition (runs in Rust with ONNX Runtime)
    ocrAvailable: () => call<boolean>('ocr_available'),
    ocrDownloadInfo: () => call<{ installed: boolean; supported: boolean; bytes: number }>('ocr_download_info'),
    ocrInstall: () => call<boolean>('ocr_install'),
    onOcrProgress: (callback: (p: { got: number; total: number }) => void) => subscribe('ocr-progress', callback),
    ocrGetDoc: (hash: string) => call('ocr_get_doc', { hash }),
    ocrSetDocScript: (hash: string, script: string | null) => call('ocr_set_doc_script', { hash, script }),
    ocrCached: (hash: string, page: number, script: string) => call('ocr_cached', { hash, page, script }),
    // The page image goes as a raw body, not JSON: a page is several MB of pixels.
    ocrRecognize: async (hash: string, page: number, script: string, image: { data: Uint8Array; width: number; height: number }) => {
        try {
            return await invoke('ocr_recognize', new Uint8Array(image.data.buffer, image.data.byteOffset, image.data.byteLength), {
                headers: {
                    'x-hash': hash,
                    'x-page': String(page),
                    'x-script': script,
                    'x-width': String(image.width),
                    'x-height': String(image.height),
                },
            });
        } catch (e) {
            throw e instanceof Error ? e : new Error(String(e));
        }
    },

    // Natural voices (sherpa-onnx in a separate process, see src-tauri/src/tts)
    ttsStatus: () => call('tts_status'),
    ttsCatalog: () => call('tts_catalog'),
    ttsInstall: (key: string) => call('tts_install', { key }),
    ttsRemove: (key: string) => call('tts_remove', { key }),
    ttsSpeak: async (key: string, text: string) => new Uint8Array(await call<ArrayBuffer>('tts_speak', { key, text })),
    onTtsProgress: (cb: (p: { key: string; stage: 'engine' | 'voice'; got: number; total: number }) => void) => subscribe('tts-progress', cb),

    // Offline dictionaries
    dictStatus: () => call<string[]>('dict_status'),
    dictAvailable: () => call('dict_available'),
    dictInstall: (lang: string) => call<string[]>('dict_install', { lang }),
    dictRemove: (lang: string) => call<string[]>('dict_remove', { lang }),
    dictLookup: (lang: string, text: string) => call('dict_lookup', { lang, text }),
    dictForms: (words: { key: string; lang: string }[]) => call<[string, string][]>('dict_forms', { words }),
    onDictProgress: (callback: (p: { lang: string; got: number; total: number }) => void) => subscribe('dict-progress', callback),

    // Phone sync over the local network
    startSyncServer: () => call<{ success: boolean; info?: { ip: string; port: number; pin: string; qrDataURL: string }; error?: string }>('start_sync_server'),
    stopSyncServer: () => call<{ success: boolean; error?: string }>('stop_sync_server'),
    onSyncStatus: (callback: (s: { status: 'uploading' | 'downloading' | 'completed' | 'error' | 'stopped'; message: string }) => void) => subscribe('sync-status', callback),
    onDataUpdated: (callback: () => void) => subscribe('data-updated', callback),

    // Updates: signed Tauri updater on Windows and Linux, a GitHub check on macOS
    checkForUpdates: () => call<{ hasUpdate: boolean; version?: string; downloadUrl?: string; releaseDate?: string; error?: string }>('check_for_updates'),
    downloadUpdate: () => call<boolean>('download_update'),
    installUpdate: () => call<void>('install_update'),
    openReleasePage: () => call<void>('open_release_page'),
    getAppVersion: () => call<string>('get_app_version'),
    onUpdateStatus: (callback: (s: { status: 'checking' | 'available' | 'not-available' | 'downloading' | 'downloaded' | 'error'; version?: string; percent?: number; message?: string }) => void) => subscribe('update-status', callback),
};

(window as unknown as { electronAPI: typeof api }).electronAPI = api;
