# LinguaReader, native interface (preview)

The same app with its interface drawn natively in Rust ([egui](https://github.com/emilk/egui) over OpenGL),
with no web view at all, to use far less memory and disk than the Electron and Tauri builds.

All the app's features are here: PDF, EPUB, comics and images (CBZ/ZIP), text recognition for scans and manga
(optional download), tap or drag to translate with every provider, word card with offline dictionaries, saving to
lists, highlights, Words page, review (flashcards, multiple choice, reverse), reading aloud (system voices and
downloadable natural voices), phone sync, Anki/backup/CSV import and export, English and Chinese interface, and
update checks.

## Layout

- `src/main.rs`: window, navigation, app state; `src/bg.rs`: background jobs
- `src/library.rs`, `src/reader.rs`, `src/words.rs`, `src/review.rs`, `src/settings.rs`, `src/io.rs`: the pages
- `src/pdf.rs` (PDFium), `src/epub.rs`, `src/images.rs`, `src/ocrtext.rs`, `src/text.rs` (saved-word matching), `src/srs.rs`
- `src/speech.rs`, `src/i18n.rs` (reads `src/locales/*.json`), `src/update.rs`, `src/widgets.rs`, `src/ui.rs`
- The whole backend is the Tauri build's own code (`src-tauri/src`: database, commands, translation, keychain,
  dictionaries, OCR, natural voices, sync, backup, Anki), compiled in unchanged through a small stand-in for the
  `tauri` crate in `shim/`. All builds share one database and data folder.

## Build

```sh
cd native
cargo build --release
```

Linux needs `libasound2-dev libdbus-1-dev libxkbcommon-dev libgl1-mesa-dev`.

PDF pages need the PDFium library next to the program: `pdfium.dll` (Windows), `libpdfium.so` (Linux) or
`libpdfium.dylib` (macOS), for example from the `pypdfium2_raw` folder of a pypdfium2 wheel on PyPI.

Windows from Linux: `rustup target add x86_64-pc-windows-gnu`, install `mingw-w64` and `nsis`, then
`cargo build --release --target x86_64-pc-windows-gnu` and `makensis` on `windows/installer.nsi`
(see `.github/workflows/native.yml`).

## Known gaps

- Right-to-left and complex-script shaping (Arabic, Hebrew, Hindi, Thai) in EPUB text: egui has no shaping yet.
  PDF and image pages are pictures, so they look right there.
- macOS has not been built or tried yet.
