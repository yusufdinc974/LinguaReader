// Prepares the files of a GitHub release from the Tauri build outputs.
//
//   node scripts/release-manifests.mjs <assets dir> <tag> [notes file]
//
// - Renames the installers to the names earlier (Electron) releases used, so
//   download links on the website and the Homebrew cask keep working.
// - Writes latest.json for Tauri's updater (Windows and Linux; signed builds).
//   macOS only checks for a newer version and opens the release page.
// - Writes latest.yml and latest-linux.yml, which the Electron app (1.4.x)
//   reads: they point it at the new installers, so current users move to the
//   Tauri build through their usual "Update available" prompt. electron-updater
//   checks the SHA-512 written here.

import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync, renameSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';

const [dir, tag, notesFile] = process.argv.slice(2);
if (!dir || !tag) {
    console.error('usage: release-manifests.mjs <assets dir> <tag> [notes file]');
    process.exit(1);
}
const version = tag.replace(/^v/, '');
const pkg = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
if (pkg.version !== version) {
    console.error(`Tag ${tag} does not match package.json version ${pkg.version}`);
    process.exit(1);
}
const repo = process.env.GITHUB_REPOSITORY || 'yusufdinc974/LinguaReader';
const url = name => `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(name)}`;
const files = readdirSync(dir);

/** Finds the one build output matching `re` and gives it (and its .sig) the release name. */
function take(re, name) {
    const found = files.filter(f => re.test(f) && !f.endsWith('.sig'));
    if (found.length !== 1) {
        throw new Error(`Expected one file matching ${re}, found: ${found.join(', ') || 'none'}`);
    }
    renameSync(path.join(dir, found[0]), path.join(dir, name));
    let signature = null;
    if (existsSync(path.join(dir, `${found[0]}.sig`))) {
        renameSync(path.join(dir, `${found[0]}.sig`), path.join(dir, `${name}.sig`));
        signature = readFileSync(path.join(dir, `${name}.sig`), 'utf8').trim();
    }
    const data = readFileSync(path.join(dir, name));
    return { name, signature, size: statSync(path.join(dir, name)).size, sha512: createHash('sha512').update(data).digest('base64') };
}

const win = take(/_x64-setup\.exe$/, `LinguaReader-Setup-${version}.exe`);
const appImage = take(/_amd64\.AppImage$/, `LinguaReader-${version}.AppImage`);
const deb = take(/_amd64\.deb$/, `linguareader_${version}_amd64.deb`);
take(/_aarch64\.dmg$/, `LinguaReader-${version}-arm64.dmg`);

const now = new Date().toISOString();
const notes = notesFile && existsSync(notesFile) ? readFileSync(notesFile, 'utf8') : '';

// Tauri updater
const platforms = {};
const add = (keys, f) => {
    if (!f?.signature) throw new Error(`${f?.name} has no updater signature (is TAURI_SIGNING_PRIVATE_KEY set?)`);
    for (const k of keys) platforms[k] = { signature: f.signature, url: url(f.name) };
};
add(['windows-x86_64', 'windows-x86_64-nsis'], win);
add(['linux-x86_64', 'linux-x86_64-appimage'], appImage);
add(['linux-x86_64-deb'], deb);
writeFileSync(path.join(dir, 'latest.json'), JSON.stringify({ version, notes, pub_date: now, platforms }, null, 2));

// electron-updater (the 1.4.x Electron app)
const yml = (entries, main) =>
    [
        `version: ${version}`,
        'files:',
        ...entries.flatMap(f => [`  - url: ${f.name}`, `    sha512: ${f.sha512}`, `    size: ${f.size}`]),
        `path: ${main.name}`,
        `sha512: ${main.sha512}`,
        `releaseDate: '${now}'`,
        '',
    ].join('\n');
writeFileSync(path.join(dir, 'latest.yml'), yml([win], win));
writeFileSync(path.join(dir, 'latest-linux.yml'), yml([appImage, deb], appImage));

console.log(readdirSync(dir).join('\n'));
