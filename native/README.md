# LinguaReader, native interface (preview)

The same app with its interface drawn natively in Rust ([egui](https://github.com/emilk/egui) over OpenGL),
with no web view at all, to use far less memory than the Electron and Tauri builds.

- `src/main.rs`: window, navigation, app state
- `src/reader.rs`: PDF pages (rendered by PDFium) and EPUB chapters (laid out as text), tap or drag to translate, word card, highlights
- `src/pages.rs`: Library, Words, Review, Settings
- `src/epub.rs`, `src/pdf.rs`, `src/text.rs` (saved-word matching, a port of `src/lib/highlight.ts`), `src/srs.rs` (port of `src/lib/srs.ts`)
- The data layer is the Tauri build's own code (`src-tauri/src/db.rs`, `translation.rs`, `secrets.rs`), compiled in unchanged,
  so all builds share one database (same folder, same schema).

## Build

```sh
cd native
cargo build --release
```

PDF pages need the PDFium library next to the program: `pdfium.dll` (Windows), `libpdfium.so` (Linux) or `libpdfium.dylib` (macOS),
for example from https://github.com/bblanchon/pdfium-binaries or the `pypdfium2_raw` folder of a pypdfium2 wheel.

Windows from Linux: `rustup target add x86_64-pc-windows-gnu`, install mingw-w64, then
`cargo build --release --target x86_64-pc-windows-gnu`.

## Not in this preview yet

OCR for scans and manga, reading aloud, offline dictionaries, phone sync, Anki and backup import/export, interface languages,
right-to-left and complex-script shaping (Arabic, Hindi, Thai), and auto-update.
