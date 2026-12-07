// End-to-end check of the Library: removing a book, and opening files by
// dragging them onto the window (issues #33 and #34).
//
//   node test/e2e/library-smoke.mjs <LinguaReader executable> [output dir]
//   E2E_APP_DIR=. node test/e2e/library-smoke.mjs node_modules/electron/dist/electron   (unpackaged, with `npx vite` running)
//
// Starts with two books in the Library, removes one through its card menu and
// checks the file is still on disk, then drops a PDF on the window and checks
// it opens and its folder is remembered for the Open dialog, and that an
// unsupported file shows an error. Drives the app over the Chrome DevTools Protocol.

import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const [exe, outDir = 'e2e-out'] = process.argv.slice(2);
if (!exe) throw new Error('usage: library-smoke.mjs <exe> [outDir]');
const fixtures = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'fixtures');
fs.mkdirSync(outDir, { recursive: true });
const sleep = ms => new Promise(r => setTimeout(r, ms));
const PORT = 9335;

const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'lr-library-'));
const args = [`--remote-debugging-port=${PORT}`, `--user-data-dir=${userData}`];
if (process.env.E2E_APP_DIR) args.unshift(process.env.E2E_APP_DIR);
if (process.platform === 'linux' && process.getuid?.() === 0) args.push('--no-sandbox');
args.push(path.join(fixtures, 'book.epub'), path.join(fixtures, 'manga.cbz'));
const proc = spawn(exe, args, { stdio: ['ignore', 'pipe', 'pipe'] });
proc.stdout.on('data', d => process.stdout.write('[main] ' + d));
proc.stderr.on('data', d => process.stdout.write('[main] ' + d));

let target;
for (let i = 0; i < 120 && !target; i++) {
    try {
        const list = await (await fetch(`http://127.0.0.1:${PORT}/json`)).json();
        target = list.find(t => t.type === 'page' && /^(file:|http:\/\/localhost)/.test(t.url));
    } catch { }
    if (!target) await sleep(500);
}
if (!target) throw new Error('The app window did not appear');
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((r, j) => { ws.addEventListener('open', r, { once: true }); ws.addEventListener('error', j, { once: true }); });
let id = 0;
const waiting = new Map();
ws.addEventListener('message', e => {
    const m = JSON.parse(e.data);
    if (m.id && waiting.has(m.id)) {
        const w = waiting.get(m.id);
        waiting.delete(m.id);
        m.error ? w.rej(new Error(m.error.message)) : w.res(m.result);
    }
    if (m.method === 'Runtime.exceptionThrown') console.log('[exception]', JSON.stringify(m.params.exceptionDetails).slice(0, 800));
});
const send = (method, params = {}) => new Promise((res, rej) => {
    const i = ++id;
    waiting.set(i, { res, rej });
    ws.send(JSON.stringify({ id: i, method, params }));
});
await send('Runtime.enable');
await send('Emulation.setDeviceMetricsOverride', { width: 1300, height: 860, deviceScaleFactor: 1, mobile: false });
const evaluate = async expr => {
    const r = await send('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails).slice(0, 400));
    return r.result.value;
};
const shot = async name => {
    const r = await send('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(path.join(outDir, name), Buffer.from(r.data, 'base64'));
};
const waitFor = async (expr, ms = 15000) => {
    const t = Date.now();
    while (Date.now() - t < ms) {
        if (await evaluate(expr).catch(() => false)) return;
        await sleep(200);
    }
    throw new Error('timed out waiting for ' + expr);
};
const click = text => evaluate(`(() => {
    const el = [...document.querySelectorAll('button, a, [role=button], .menu-item')].find(e => e.textContent.trim().includes(${JSON.stringify(text)}) && e.offsetParent !== null);
    if (!el) throw new Error('no button with ' + ${JSON.stringify(text)});
    el.click();
    return true;
})()`);
const check = (cond, msg) => {
    if (!cond) throw new Error(msg);
    console.log('ok  ', msg);
};


// Drag files onto the window the way the OS does
const dropFiles = async files => {
    const data = { items: [], files, dragOperationsMask: 1 };
    await send('Input.dispatchDragEvent', { type: 'dragEnter', x: 600, y: 400, data });
    await send('Input.dispatchDragEvent', { type: 'dragOver', x: 600, y: 400, data });
    await sleep(200);
    const overlay = await evaluate(`document.body.textContent.includes('Drop to open')`);
    await send('Input.dispatchDragEvent', { type: 'drop', x: 600, y: 400, data });
    return overlay;
};

let failed = false;
try {
    await waitFor('!!window.electronAPI', 30000);
    await sleep(1500);
    const titles = () => evaluate(`document.querySelector('main').textContent`);
    await waitFor(`document.querySelector('main').textContent.includes('Continue reading')`);
    check(/book/i.test(await titles()) && /manga/i.test(await titles()), 'both books are in the Library');

    // macOS: a real screenshot, with the window buttons drawn by the system (#32).
    // CDP screenshots show only the page, so use screencapture.
    const nativeShot = async name => {
        if (process.platform !== 'darwin') return;
        await sleep(500);
        try {
            execFileSync('screencapture', ['-x', path.join(outDir, name)]);
            console.log('saved', name);
        } catch (e) {
            console.log('screencapture failed:', e.message);
        }
    };
    await nativeShot('macos-library-window.png');

    // Remove the manga through its "More options" button
    const opened = await evaluate(`(() => {
        const card = [...document.querySelectorAll('main .group.relative')].find(c => /manga/i.test(c.textContent));
        card.querySelector('[aria-label="More options"]').click();
        return true;
    })()`);
    check(opened, 'the card has a More options button');
    await sleep(200);
    await shot('library-1-menu.png');
    await click('Remove from Library');
    await sleep(200);
    check(await evaluate(`document.querySelector('[role=dialog]')?.textContent.includes('saved words stay')`), 'removing asks for confirmation first');
    await shot('library-2-confirm.png');
    await evaluate(`[...document.querySelectorAll('[role=dialog] button')].find(b => b.textContent.trim() === 'Remove').click()`);
    await sleep(500);
    check(!/manga/i.test(await titles()) && /book/i.test(await titles()), 'the manga is gone from the Library, the other book stays');
    check(fs.existsSync(path.join(fixtures, 'manga.cbz')), 'the file itself is still on disk');
    check(!(await evaluate(`window.electronAPI.getRecentPdfs()`)).some(p => /manga/.test(p.path)), 'the removal is saved');

    // Right-click opens the same menu
    await evaluate(`(() => {
        const card = [...document.querySelectorAll('main .group.relative')].find(c => /book/i.test(c.textContent));
        card.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
    })()`);
    await sleep(200);
    check(await evaluate(`[...document.querySelectorAll('.menu-item')].some(b => b.textContent.includes('Remove from Library') && b.offsetParent)`), 'right-clicking a card opens its menu');
    await evaluate(`document.querySelector('main > div').dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))`);

    // Drag and drop a PDF
    const pdf = path.join(fixtures, 'scanned-book.pdf');
    check(await dropFiles([pdf]), 'dragging a file over the window shows the drop area');
    await waitFor(`location.hash.includes('reader')`);
    await sleep(1500);
    check(await evaluate(`document.querySelector('header')?.textContent.includes('scanned')`), 'a dropped PDF opens in the Reader');
    await nativeShot('macos-reader-window.png');
    await evaluate(`document.querySelector('[aria-label="Focus mode"]').click()`);
    await sleep(400);
    await nativeShot('macos-focus-window.png');
    await evaluate(`document.querySelector('[aria-label="Focus mode"]').click()`);
    await shot('library-3-dropped.png');
    check((await evaluate(`window.electronAPI.getRecentPdfs()`)).some(p => p.path === pdf), 'the dropped file is added to the Library');
    // The page can't read this setting, so look in the database
    const { DatabaseSync } = await import('node:sqlite');
    const store = new DatabaseSync(path.join(userData, 'linguareader.db'), { readOnly: true });
    const folder = store.prepare("SELECT value FROM user_settings WHERE key = 'last_open_folder'").get()?.value;
    store.close();
    check(folder === fixtures, 'its folder is remembered for the Open dialog');

    // An unsupported file shows a message and opens nothing
    await dropFiles([path.join(fixtures, 'kaikki-sample.jsonl')]);
    await waitFor(`document.querySelector('[role=alert]')?.textContent.includes("can't open")`, 5000);
    check(true, 'dropping an unsupported file shows an error');
    await shot('library-4-unsupported.png');
} catch (e) {
    failed = true;
    console.log('FAIL', e.message);
    await shot('library-failure.png').catch(() => { });
} finally {
    ws.close();
    proc.kill();
    await sleep(1000);
    fs.rmSync(userData, { recursive: true, force: true, maxRetries: 5 });
}
process.exit(failed ? 1 : 0);
