// Assemble a static site with a versioned module graph. Old tabs can still
// request their original language packs during a rolling site update.
import { cpSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

process.chdir(fileURLToPath(new URL('.', import.meta.url)));
const version = readFileSync('../Cargo.toml', 'utf8').match(/^version = "([\d.]+)"/m)[1];
const base = `club-${version}`;
const out = `dist/${base}`;
rmSync('dist', { recursive: true, force: true });
mkdirSync(out, { recursive: true });
const copy = (src, dest = src) => cpSync(src, dest, { recursive: true });
for (const file of ['app.js', 'config.js', 'js', 'locales', 'css/base.css', 'css/tokens.css']) {
  copy(`../web/${file}`, `${out}/${file}`);
}
// Share the seat / buy-in transaction and active-game strip, not the old lobby.
renameSync(`${out}/js/screens/lobby.js`, `${out}/js/screens/seat-flow.js`);
for (const file of ['js', 'locales', 'css', 'art', 'favicon.svg']) copy(file, `${out}/${file}`);
copy('../web/robots.txt', 'dist/robots.txt');
copy('favicon.svg', 'dist/favicon.svg');
const text = (file) => readFileSync(file, 'utf8');
writeFileSync('dist/index.html', text('index.html').replaceAll('%BASE%', base));

// Extend the shared formatter and early, pre-paint locale negotiation together.
const extra = { de: 'Deutsch', fr: 'Français', it: 'Italiano', ja: '日本語', ko: '한국어', nl: 'Nederlands', tr: 'Türkçe' };
const entries = Object.entries(extra).map(([code, name]) =>
  `  { code: '${code}', name: '${name}', dir: 'ltr', intl: '${code}' },`).join('\n');
const localeFile = `${out}/js/core/i18n.js`;
const marker = 'export const LOCALES = [';
if (!text(localeFile).includes(marker)) throw new Error('Missing shared locale registry');
writeFileSync(localeFile, text(localeFile).replace(marker, `${marker}\n${entries}`));
writeFileSync(`${out}/theme-init.js`, text('../web/theme-init.js')
  .replace('var languages = {', `var languages = { ${Object.keys(extra).map(code => `${code}: 0`).join(', ')},`)
  .replace("'/locales/'", `'/${base}/locales/'`));

if (process.argv.includes('--check')) {
  const { execFileSync } = await import('node:child_process');
  copy('../web/tools', `${out}/tools`);
  const schema = `${out}/tools/plurals.json`;
  const plurals = JSON.parse(text(schema));
  for (const code of Object.keys(extra)) {
    plurals[code] = ['ja', 'ko'].includes(code) ? ['other'] :
      ['fr', 'it'].includes(code) ? ['one', 'many', 'other'] : ['one', 'other'];
  }
  writeFileSync(schema, JSON.stringify(plurals));
  try {
    execFileSync(process.execPath, [`${out}/tools/i18n.mjs`, 'check'], { stdio: 'inherit' });
  } finally {
    rmSync(`${out}/tools`, { recursive: true });
  }
}
