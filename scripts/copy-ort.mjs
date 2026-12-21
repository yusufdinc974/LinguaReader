// Copies the ONNX Runtime library that ships with onnxruntime-node into
// src-tauri/resources/ort/, so the Tauri app can load it for text recognition.
// The Electron build uses the same library through onnxruntime-node itself.
//
//   node scripts/copy-ort.mjs            for this machine
//   node scripts/copy-ort.mjs --optional never fail (dev without the package)

import { copyFileSync, existsSync, mkdirSync, readdirSync, rmSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const optional = process.argv.includes('--optional');
const platform = process.env.ORT_PLATFORM || process.platform;
const arch = process.env.ORT_ARCH || process.arch;

// Source name in the npm package → name the Rust side loads (see src-tauri/src/ocr/service.rs).
const NAMES = {
    win32: ['onnxruntime.dll', 'onnxruntime.dll'],
    darwin: ['libonnxruntime.1.dylib', 'libonnxruntime.dylib'],
    linux: ['libonnxruntime.so.1', 'libonnxruntime.so'],
};

function fail(msg) {
    console.error(`copy-ort: ${msg}`);
    process.exit(optional ? 0 : 1);
}

const names = NAMES[platform];
if (!names) fail(`no ONNX Runtime build for ${platform}`);
const srcDir = path.join(root, 'node_modules', 'onnxruntime-node', 'bin', 'napi-v6', platform, arch);
const src = path.join(srcDir, names[0]);
if (!existsSync(src)) fail(`${src} is missing (run npm install)`);

const outDir = path.join(root, 'src-tauri', 'resources', 'ort');
mkdirSync(outDir, { recursive: true });
for (const f of readdirSync(outDir)) rmSync(path.join(outDir, f));
copyFileSync(src, path.join(outDir, names[1]));
console.log(`copy-ort: ${platform}/${arch} → resources/ort/${names[1]}`);
