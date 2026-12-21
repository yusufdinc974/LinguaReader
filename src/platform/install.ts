// Electron's preload sets window.electronAPI. In the Tauri build there is no
// preload, so the Tauri version of the API is loaded here instead.
if (!window.electronAPI && '__TAURI_INTERNALS__' in window) {
    await import('./tauri');
}
export { };
