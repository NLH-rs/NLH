// Assemble a static site with a versioned module graph. Old tabs can still
// request their original language packs during a rolling site update.
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, normalize } from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

process.chdir(fileURLToPath(new URL('.', import.meta.url)));
const version = readFileSync('VERSION', 'utf8').trim();
if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error('Expected a numeric club version (major.minor.patch)');
const base = `club-${version}`;
const out = `dist/${base}`;
if (process.argv.includes('--check')) {
  execFileSync(process.execPath, ['tools/i18n.mjs', 'check'], { stdio: 'inherit' });
}
rmSync('dist', { recursive: true, force: true });
mkdirSync(out, { recursive: true });
for (const file of ['app.js', 'config.js', 'js', 'locales', 'css', 'art', 'favicon.svg', 'favicon.ico']) {
  cpSync(file, `${out}/${file}`, { recursive: true });
}
for (const file of ['robots.txt', 'favicon.svg', 'favicon.ico']) cpSync(file, `dist/${file}`);
const text = (file) => readFileSync(file, 'utf8');
writeFileSync(`${out}/theme-init.js`, text('theme-init.js').replaceAll('%BASE%', base));
// Most unfurlers don't run JavaScript. Serve the matching static entry
// point for deep links; never embed player details or private cards.
const origin = new URL(process.env.NLH_WEB_ORIGIN ?? 'https://nlhe.top');
if (!['http:', 'https:'].includes(origin.protocol)) throw new Error('Expected an HTTP(S) web origin');
// Every statically imported module, found from app.js. Hinting them all lets the
// browser fetch the whole graph in parallel instead of one import level at a time.
const staticImport = /^\s*(?:(?:import|export)\b[^'"`;]*?\bfrom|import)\s*['"](\.[^'"]+)['"]/gm;
function moduleGraph(entry) {
  const seen = new Set();
  const visit = (file) => {
    if (seen.has(file)) return;
    seen.add(file);
    for (const [, specifier] of text(file).matchAll(staticImport)) visit(normalize(join(dirname(file), specifier)));
  };
  visit(entry);
  seen.delete(entry);
  return [...seen].sort();
}
const preload = moduleGraph('app.js').map((file) => `<link rel="modulepreload" href="/${base}/${file}">`).join('\n  ');
const template = text('index.html').replaceAll('%MODULEPRELOAD%', preload).replaceAll('%BASE%', base).replaceAll('%ORIGIN%', origin.origin);
for (const [file, title, description] of [
  ['index', "NLHE | No-Limit Hold'em", 'Play cash games and tournaments or replay a hand, street by street.'],
  ['hand', 'Hand replay | NLHE', "Watch this No-Limit Hold'em hand and step through the action from deal to showdown."],
  ['tournament', 'Tournament | NLHE', 'See the tournament field, buy-in, blind levels and prizes on NLHE.'],
  ['table', 'Poker table | NLHE', "Watch the action or take a seat at this No-Limit Hold'em table."],
]) {
  writeFileSync(`dist/${file}.html`, template.replaceAll('%TITLE%', title).replaceAll('%DESCRIPTION%', description));
}
