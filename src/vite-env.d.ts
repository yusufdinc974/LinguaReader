/// <reference types="vite/client" />

interface TranslationSettings {
    config: {
        provider: 'mymemory' | 'deepl' | 'gemini' | 'deepseek' | 'custom';
        models: { gemini: string; deepseek: string; custom: string };
        customBaseUrl: string;
    };
    keys: Record<'deepl' | 'gemini' | 'deepseek' | 'custom', { saved: boolean; hint: string }>;
}

interface RecentPdf {
    id: number;
    name: string;
    path: string;
    last_opened: string;
    last_page?: number | null;
    page_count?: number | null;
}

interface WordFamiliarity {
    id: number;
    word_lower: string;
    familiarity_level: number;
    translation: string | null;
    easiness_factor: number;
    interval: number;
    repetitions: number;
    next_review_date: string | null;
    last_review_date: string | null;
    updated_at: string;
}

interface Window {
    electronAPI: {
        // PDF
        openPdfDialog: () => Promise<{
            name: string;
            path: string;
            data: string;
            bytes?: Uint8Array;
        } | null>;
        openDroppedFile: (file: File) => Promise<{ name: string; path: string; data: string; bytes?: Uint8Array } | { error: 'unsupported' | 'unreadable' }>;
        platform: string;

        // Text recognition (OCR)
        ocrAvailable: () => Promise<boolean>;
        /** Tauri build only: text recognition is a one-time download. */
        ocrDownloadInfo?: () => Promise<{ installed: boolean; supported: boolean; bytes: number }>;
        ocrInstall?: () => Promise<boolean>;
        onOcrProgress?: (callback: (p: { got: number; total: number }) => void) => () => void;
        ocrGetDoc: (hash: string) => Promise<{ script: import('../electron/ocr/types').ScriptId; chosen: boolean } | null>;
        ocrSetDocScript: (hash: string, script: import('../electron/ocr/types').ScriptId | null) => Promise<boolean>;
        ocrCached: (hash: string, page: number, script: import('../electron/ocr/types').ScriptId | 'auto') => Promise<import('../electron/ocr/types').OcrPage | null>;
        ocrRecognize: (
            hash: string,
            page: number,
            script: import('../electron/ocr/types').ScriptId | 'auto',
            image: { data: Uint8Array; width: number; height: number },
        ) => Promise<import('../electron/ocr/types').OcrPage>;

        // Word Lists
        getWordLists: () => Promise<Array<{
            id: number;
            name: string;
            description: string;
            created_at: string;
            color?: string;
        }>>;
        createWordList: (name: string, description: string, color?: string) => Promise<number>;
        deleteWordList: (id: number) => Promise<boolean>;
        updateWordList: (id: number, name: string, description: string) => Promise<boolean>;

        // Words
        getWordsInList: (listId: number) => Promise<Array<{
            id: number;
            word: string;
            translation: string;
            source_language: string;
            target_language: string;
            sentence_context: string;
            pdf_name: string;
            created_at: string;
            mastery_level: number;
            familiarity_level?: number;
            easiness_factor?: number;
            next_review_date?: string;
        }>>;
        getAllWords: () => Promise<Array<{
            id: number;
            word: string;
            translation: string;
            source_language: string;
            target_language: string;
            sentence_context: string;
            pdf_name: string;
            created_at: string;
            mastery_level: number;
            familiarity_level?: number;
            easiness_factor?: number;
            next_review_date?: string;
        }>>;
        addWord: (
            word: string,
            translation: string,
            sourceLang: string,
            targetLang: string,
            context: string,
            pdfName: string
        ) => Promise<number>;
        addWordToList: (wordId: number, listId: number) => Promise<boolean>;
        removeWordFromList: (wordId: number, listId: number) => Promise<boolean>;
        moveWordToList: (wordId: number, fromListId: number, toListId: number) => Promise<{ success: boolean; message?: string }>;
        updateWordMastery: (wordId: number, masteryLevel: number) => Promise<boolean>;
        deleteWord: (id: number) => Promise<boolean>;
        getWordByLower: (wordLower: string) => Promise<{ id: number } | null>;

        // Quiz
        saveQuizResult: (
            listId: number,
            score: number,
            total: number,
            quizType: string
        ) => Promise<number>;
        getQuizResults: (listId?: number) => Promise<Array<{
            id: number;
            word_list_id: number;
            score: number;
            total_questions: number;
            quiz_type: string;
            completed_at: string;
            list_name?: string;
        }>>;

        // Stats
        getStats: () => Promise<{
            totalWords: number;
            totalLists: number;
            totalQuizzes: number;
            averageScore: number;
            masteryDistribution: Array<{ mastery_level: number; count: number }>;
            recentQuizzes: Array<{
                id: number;
                word_list_id: number;
                score: number;
                total_questions: number;
                quiz_type: string;
                completed_at: string;
                list_name?: string;
            }>;
        }>;

        // Settings
        getSetting: (key: string) => Promise<string | undefined>;
        setSetting: (key: string, value: string) => Promise<boolean>;
        /** Whether a DeepL key is saved, and its last 4 characters. The key itself never reaches the page. */
        getDeeplKeyStatus: () => Promise<{ saved: boolean; hint: string }>;
        /** Saves the DeepL key (empty string removes it). */
        setDeeplKey: (key: string) => Promise<boolean>;
        translateText: (text: string, targetLang?: string, opts?: { noFallback?: boolean }) => Promise<{ translatedText: string; detectedLanguage: string; source: string }>;
        /** Chosen provider, model names, custom base URL, and which keys are saved (never the keys). */
        getTranslationSettings: () => Promise<TranslationSettings>;
        setTranslationConfig: (config: Partial<TranslationSettings['config']>) => Promise<boolean>;
        /** Saves a provider's API key (empty string removes it). */
        setProviderKey: (provider: 'deepl' | 'gemini' | 'deepseek' | 'custom', key: string) => Promise<{ ok: boolean; error?: string }>;

        // Recent PDFs
        getRecentPdfs: () => Promise<RecentPdf[]>;
        addRecentPdf: (name: string, path: string) => Promise<boolean>;
        removeRecentPdf: (path: string) => Promise<boolean>;
        openPdfByPath: (path: string) => Promise<{
            name: string;
            path: string;
            data: string;
            bytes?: Uint8Array;
        } | null>;
        getLastPdfPath: () => Promise<string | undefined>;
        getPdfProgress: (path: string) => Promise<{ last_page: number | null; page_count: number | null } | null>;
        setPdfProgress: (path: string, page: number, pageCount: number) => Promise<boolean>;

        // Word Familiarity with SRS
        getWordFamiliarity: (wordLower: string) => Promise<WordFamiliarity | null>;
        setWordFamiliarity: (wordLower: string, level: number, translation: string, ef?: number) => Promise<boolean>;
        updateWordSRS: (
            wordLower: string,
            ef: number,
            interval: number,
            repetitions: number,
            nextReviewDate: string,
            familiarityLevel: number
        ) => Promise<boolean>;
        getAllWordFamiliarity: () => Promise<WordFamiliarity[]>;
        getWordsDueForReview: () => Promise<WordFamiliarity[]>;
        getReviewSchedule: () => Promise<{
            overdue: number;
            dueToday: number;
            dueSoon: number;
            good: number;
            mastered: number;
            totalWords: number;
            upcomingDays: { [date: string]: number };
        }>;
        getWordColors: (listIds?: number[]) => Promise<{ word_lower: string; color: string; source_language: string | null }[]>;

        // Data Import/Export
        exportData: () => Promise<{ success: boolean; path?: string; error?: string }>;
        importData: () => Promise<{ success: boolean; imported?: { lists: number; words: number; familiarity: number }; anki?: import('../electron/ankiTypes').AnkiOpenResult; error?: string }>;
        importParsedBackup: (data: unknown) => Promise<{ success: boolean; imported?: { lists: number; words: number; familiarity: number }; error?: string }>;
        parseImportFile: () => Promise<{
            success: boolean;
            cancelled?: boolean;
            type?: 'full-backup' | 'words-only';
            data?: unknown;
            listName?: string | null;
            listDescription?: string;
            words?: Array<{ word: string; translation: string; source_language?: string; target_language?: string }>;
            error?: string;
        }>;
        importWordsToList: (listId: number, words: Array<{ word: string; translation: string; source_language?: string; target_language?: string }>) => Promise<{
            success: boolean;
            imported?: { words: number; familiarity: number };
            error?: string;
        }>;
        exportList: (listId: number, includeProgress: boolean) => Promise<{
            success: boolean;
            path?: string;
            wordCount?: number;
            error?: string;
        }>;
        exportListFile: (listId: number, format: 'apkg' | 'csv') => Promise<{ success: boolean; cancelled?: boolean; path?: string; wordCount?: number; error?: string }>;
        ankiOpen: () => Promise<import('../electron/ankiTypes').AnkiOpenResult>;
        ankiImport: (opts: import('../electron/ankiTypes').AnkiImportOptions) => Promise<{ success: boolean; added?: number; existing?: number; progress?: number; listId?: number; error?: string }>;

        // Auto-update
        checkForUpdates: () => Promise<{
            hasUpdate: boolean;
            version?: string;
            downloadUrl?: string;
            releaseDate?: string;
            error?: string;
        }>;
        downloadUpdate: () => Promise<boolean>;
        installUpdate: () => Promise<void>;
        openReleasePage: () => Promise<void>;
        getAppVersion: () => Promise<string>;
        onUpdateStatus: (callback: (status: {
            status: 'checking' | 'available' | 'not-available' | 'downloading' | 'downloaded' | 'error';
            version?: string;
            percent?: number;
            message?: string;
        }) => void) => () => void;

        onSyncStatus: (callback: (status: {
            status: 'uploading' | 'downloading' | 'completed' | 'error' | 'stopped';
            message: string
        }) => void) => () => void;

        onDataUpdated: (callback: () => void) => () => void;

        // Pronunciation (Piper natural voices, see electron/tts.ts)
        ttsStatus: () => Promise<{ supported: boolean; engine: boolean; voices: string[] }>;
        ttsCatalog: () => Promise<{ key: string; code: string; family: string; language: string; country: string; name: string; quality: string; sizeBytes: number }[]>;
        ttsInstall: (key: string) => Promise<string[]>;
        ttsRemove: (key: string) => Promise<string[]>;
        ttsSpeak: (key: string, text: string) => Promise<Uint8Array>;
        onTtsProgress: (callback: (p: { key: string; stage: 'engine' | 'voice'; got: number; total: number }) => void) => () => void;

        // Offline dictionaries (see electron/dictionary.ts)
        dictStatus: () => Promise<string[]>;
        dictAvailable: () => Promise<{ lang: string; file: string; bytes: number; sha256: string; entries: number }[]>;
        dictInstall: (lang: string) => Promise<string[]>;
        dictRemove: (lang: string) => Promise<string[]>;
        dictLookup: (lang: string, text: string) => Promise<import('./types').DictEntry[] | null>;
        dictForms: (words: { key: string; lang: string }[]) => Promise<[string, string][]>;
        onDictProgress: (callback: (p: { lang: string; got: number; total: number }) => void) => () => void;

        // Sync Server
        startSyncServer: () => Promise<{ success: boolean; info?: { ip: string; port: number; pin: string; qrDataURL: string }; error?: string }>;
        stopSyncServer: () => Promise<{ success: boolean; error?: string }>;
    };
}
