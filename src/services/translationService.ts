import type { TranslationResult } from '../types';
import { t } from '../i18n';

export async function translateText(
    text: string,
    targetLang: string = 'en',
    opts?: { noFallback?: boolean }
): Promise<TranslationResult> {
    try {
        // The main process calls the provider chosen in Settings (MyMemory, DeepL, Gemini, DeepSeek or a custom endpoint)
        return await window.electronAPI.translateText(text, targetLang, opts);
    } catch (error) {
        console.error('Translation failed:', error);
        throw new Error(translationErrorMessage(error));
    }
}

/** "Error invoking remote method 'translate-text': Error: X" → "X" */
export function translationErrorMessage(error: unknown): string {
    const msg = String((error as Error)?.message ?? error ?? '');
    return msg.replace(/^Error invoking remote method '[^']+':\s*/, '').replace(/^(Error|TranslationError):\s*/, '').trim() || t('card.failedShort');
}

// Available languages for translation target
export const SUPPORTED_LANGUAGES = [
    { code: 'en', name: 'English' },
    { code: 'fr', name: 'French' },
    { code: 'de', name: 'German' },
    { code: 'it', name: 'Italian' },
    { code: 'pl', name: 'Polish' },
    { code: 'pt', name: 'Portuguese' },
    { code: 'es', name: 'Spanish' },
    { code: 'tr', name: 'Turkish' },
    { code: 'uk', name: 'Ukrainian' },
    { code: 'vi', name: 'Vietnamese' },
    { code: 'nl', name: 'Dutch' },
    { code: 'sv', name: 'Swedish' },
    { code: 'da', name: 'Danish' },
    { code: 'no', name: 'Norwegian' },
    { code: 'fi', name: 'Finnish' },
    { code: 'cs', name: 'Czech' },
    { code: 'ro', name: 'Romanian' },
    { code: 'hu', name: 'Hungarian' },
    { code: 'id', name: 'Indonesian' },
    { code: 'ru', name: 'Russian' },
    { code: 'zh-CN', name: 'Chinese (Simplified)' },
    { code: 'zh-TW', name: 'Chinese (Traditional)' },
    { code: 'ja', name: 'Japanese' },
    { code: 'ko', name: 'Korean' },
    { code: 'ar', name: 'Arabic' },
    { code: 'el', name: 'Greek' },
    { code: 'bg', name: 'Bulgarian' },
];
