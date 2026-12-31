// Assembles the licence files of the Windows dependency graph. Node alone, no package.
//
// No paths, local checkout details, build arguments or Cargo configuration are exported.
// Usage: node scripts/notices.js <NOTICES.txt> [--check-files]
'use strict';
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..');
const TARGET = 'x86_64-pc-windows-msvc';
const cargo = (...args) => execFileSync('cargo', args, {
    cwd: ROOT, encoding: 'utf8', maxBuffer: 256 * 1024 * 1024, stdio: ['ignore', 'pipe', 'inherit'],
});
const stop = (problem) => { throw new Error(problem); };
const isFile = (file) => fs.existsSync(file) && fs.statSync(file).isFile();
// Whatever line ends the checkout or the package has, the result is the same.
const read = (file) => fs.readFileSync(file).toString('utf8').replace(/\r\n?/g, '\n');
// Spaces of every kind, but not a byte order mark, which `trim` would take.
const strip = (text) => text.replace(/^(?:(?!\ufeff)[\s\x1c-\x1f\x85])+|(?:(?!\ufeff)[\s\x1c-\x1f\x85])+$/g, '');
const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

const meta = JSON.parse(cargo('metadata', '--format-version', '1', '--frozen', '--filter-platform', TARGET));
// "metadata" also lists optional renderers. Only the normal Windows dependency tree is relevant
// to this build, excluding tests and the build environment.
const tree = cargo('tree', '--workspace', '--edges', 'normal', '--target', TARGET, '--frozen',
    '--prefix', 'none', '--format', '{p}').split(/\r?\n/).filter((row) => row.trim());
const resolved = new Set(tree.map((row) => row.trim().split(/\s+/).slice(0, 2).join(' ')));
const seen = meta.packages.filter((p) => resolved.has(`${p.name} v${p.version}`));
if (seen.length !== resolved.size) stop('Unable to match the release dependency tree');

const extra = path.join(ROOT, 'scripts', 'licenses');
const slint = meta.packages.find((p) => p.name === 'slint');
const slintLicense = path.join(path.dirname(slint.manifest_path), 'LICENSES', 'LicenseRef-Slint-Royalty-free-2.0.md');
// Each text once, numbered in the order met.
const licenses = new Map();
const number = (text) => {
    if (!licenses.has(text)) licenses.set(text, licenses.size + 1);
    return licenses.get(text);
};

let notices = read(path.join(ROOT, 'crates', 'rigsapp-controllers', 'NOTICES.txt'));
notices += '\n\nRigsapp Windows dependencies\n\n';
notices += 'Made with Slint – https://slint.dev/\nSlint Royalty-free Desktop, Mobile, and Web Applications License 2.0\nhttps://slint.dev/legal/royalty-free/\n\n';
number(strip(read(path.join(extra, 'apache.txt'))));
notices += "MediaPipe Selfie Segmentation (the webcam's background effects), Google   Apache-2.0   [1]\n";
notices += "The network's weights, unchanged, in a file of Rigsapp's own.\nhttps://github.com/google-ai-edge/mediapipe\n\n";
for (const [title, link, file] of [
    ["PawnIO (driver for the motherboard's fans), namazso   GPL-2.0-or-later WITH its own exception", 'PawnIO', 'LICENSE-driver.txt'],
    ['PawnIO.Modules (LpcIO, IntelMSR, AMDFamily17, SmbusI801), namazso   LGPL-2.1', 'PawnIO.Modules', 'LICENSE-modules.txt'],
]) {
    notices += `${title}   [${number(strip(read(path.join(ROOT, 'third_party', 'pawnio', file))))}]\n`;
    notices += `Unchanged, installed only when the user asks for it. Source: https://github.com/namazso/${link}\n\n`;
}
notices += "DeepFilterNet 3 (the microphone's voice isolation), Hendrik Schröter   MIT OR Apache-2.0   [1]\n";
notices += "The network's weights, in a file of Rigsapp's own; some as 8-bit whole numbers.\nhttps://github.com/Rikorose/DeepFilterNet\n\n";
notices += `Phosphor Icons (the icons of the menu near the clock)   MIT   [${number(strip(read(path.join(ROOT, 'crates', 'rigsapp-service', 'icons', 'LICENSE'))))}]\n`;
notices += 'https://github.com/phosphor-icons/core\n\n';

const KINDS = ['license', 'licence', 'copyright', 'notice', 'copying', 'unlicense', 'authors'];
const unavailable = [];
seen.sort((a, b) => order(a.name, b.name) || order(a.version, b.version));
for (const p of seen) {
    if (!p.source) continue;
    const folder = path.dirname(p.manifest_path);
    const files = fs.readdirSync(folder)
        .filter((name) => KINDS.some((kind) => name.toLowerCase().startsWith(kind)))
        .sort((a, b) => order(a.toLowerCase(), b.toLowerCase()) || order(a, b))
        .map((name) => path.join(folder, name));
    if (p.license_file) files.push(path.resolve(folder, p.license_file));
    const expression = p.license || '';
    if (expression.includes('LicenseRef-Slint-Royalty-free-2.0')) files.push(slintLicense);
    if (!files.some(isFile)) {
        if (expression.includes('Apache-2.0')) files.push(path.join(extra, 'apache.txt'));
        else if (expression === 'BSL-1.0') files.push(path.join(extra, 'boost.txt'));
        else if (expression === 'MIT' && ['rspolib 0.1.2', 'taffy 0.15.1'].includes(`${p.name} ${p.version}`)) {
            files.push(path.join(extra, `${p.name}.txt`));
        }
    }
    const ids = new Set();
    for (const file of files) {
        if (!isFile(file) || fs.statSync(file).size > 250000) continue;
        const text = strip(read(file));
        if (text && !text.includes('\0')) ids.add(number(text));
    }
    if (!ids.size) unavailable.push(`${p.name} ${p.version}`);
    notices += `${p.name} ${p.version}   ${p.license || 'see notices'}   `;
    notices += [...ids].sort((a, b) => a - b).map((id) => `[${id}]`).join(', ');
    notices += `\nhttps://crates.io/crates/${p.name}/${p.version}\n`;
}
for (const [text, id] of licenses) notices += `\n\n------- [${id}] -------\n\n${text}\n`;
if (unavailable.length) stop(`Review missing notices before publication: ${unavailable.join(', ')}`);
if (!process.argv[2]) stop('Usage: node scripts/notices.js <NOTICES.txt> [--check-files]');
const destination = path.resolve(process.argv[2]);
fs.writeFileSync(destination, notices);
console.log(`${seen.length} packages inspected, ${licenses.size} distinct notices.`);

// Scan bytes, including unaligned UTF-16LE literals in PE resources.
if (process.argv.includes('--check-files')) {
    const lower = (bytes) => {
        for (let at = 0; at < bytes.length; at++) if (bytes[at] >= 65 && bytes[at] <= 90) bytes[at] += 32;
        return bytes;
    };
    const profile = process.env.USERPROFILE || stop('USERPROFILE is not set');
    const patterns = [ROOT, profile, '\\Users\\', '\\AppData\\', 'signing-v1.dpapi']
        .flatMap((pattern) => [pattern, pattern.replaceAll('\\', '/')])
        .flatMap((pattern) => ['utf8', 'utf16le'].map((encoding) => lower(Buffer.from(pattern, encoding))));
    const beside = ['Guide.md', 'Rigsapp.exe', 'rigsapp-cli.exe', 'rigsapp-service.exe', 'rigsapp-pad.exe', 'rigsapp-setup.exe'];
    for (const file of [destination, ...beside.map((name) => path.join(path.dirname(destination), name))]) {
        const content = lower(fs.readFileSync(file));
        if (patterns.some((pattern) => content.includes(pattern))) stop(`Build path or publisher data in ${path.basename(file)}`);
    }
    console.log('No developer paths found in the distribution files.');
}
