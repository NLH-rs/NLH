#!/usr/bin/env node
// Keeps the language files in step with English. Run from anywhere:
//
//   node web/tools/i18n.mjs check   keys used in the code exist in en.js, every
//                                   language has exactly the keys it needs, with
//                                   the same {placeholders}; prints progress
//   node web/tools/i18n.mjs sync    rewrites every language file in en.js's
//                                   order: translations are kept verbatim, new
//                                   keys are added as English marked `// TODO`,
//                                   plural forms follow the language's CLDR
//                                   categories, removed keys are dropped
//   node web/tools/i18n.mjs add xx  (after adding { code: 'xx', ... } to LOCALES
//                                   in js/core/i18n.js) creates locales/xx.js
//   node web/tools/i18n.mjs plurals  refresh the catalog schema from this Node's ICU
//
// No dependencies; `check` exits with 1 on a problem, so it can run in CI.

import { readFileSync, readdirSync, writeFileSync, existsSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const web = join(dirname(fileURLToPath(import.meta.url)), '..');
const localesDir = join(web, 'locales');
const TODO = '// TODO';
const CATEGORIES = ['zero', 'one', 'two', 'few', 'many', 'other'];

// i18n.js needs a browser (document); read the language list from its source instead.
function languages() {
  const source = readFileSync(join(web, 'js/core/i18n.js'), 'utf8');
  const block = source.slice(source.indexOf('export const LOCALES = ['), source.indexOf('];', source.indexOf('export const LOCALES = [')));
  return [...block.matchAll(/code: '([^']+)', name: '([^']+)', dir: '(ltr|rtl)', intl: '([^']+)'/g)].map(([, code, name, dir, intl]) => ({ code, name, dir, intl }));
}

const flatten = (object, prefix = '', out = {}) => {
  for (const [key, value] of Object.entries(object)) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (value !== null && typeof value === 'object') flatten(value, path, out);
    else out[path] = String(value);
  }
  return out;
};

async function load(code) {
  const url = pathToFileURL(join(localesDir, `${code}.js`)).href;
  return flatten((await import(`${url}?${Date.now()}`)).default);
}

const names = (text) => new Set([...text.matchAll(/\{(\w+)\}/g)].map((m) => m[1]));
const split = (key) => {
  const dot = key.lastIndexOf('.');
  return dot > 0 && CATEGORIES.includes(key.slice(dot + 1)) ? [key.slice(0, dot), key.slice(dot + 1)] : [key, null];
};

/** The base keys of English and, for plural ones, their forms. */
function groups(en) {
  const out = new Map();
  for (const key of Object.keys(en)) {
    const [base, category] = split(key);
    if (category && !(`${base}.other` in en)) out.set(key, { plural: false });
    else if (!out.has(base)) out.set(base, { plural: Boolean(category) });
  }
  return out;
}

// The catalog is a versioned schema. A Node upgrade must not silently add or
// delete translated forms during sync. Browsers still select via Intl, with
// the required `other` form as fallback for newer categories.
const schemaFile = join(web, 'tools/plurals.json');
const discover = (def) => new Intl.PluralRules(def.intl).resolvedOptions().pluralCategories;
const schema = existsSync(schemaFile) ? JSON.parse(readFileSync(schemaFile, 'utf8')) : {};

function categoriesOf(def) {
  const categories = schema[def.intl];
  if (!Array.isArray(categories) || !categories.includes('other') || !categories.every((c) => CATEGORIES.includes(c))) {
    throw new Error(`Missing or invalid plural schema for ${def.intl}; run node web/tools/i18n.mjs plurals`);
  }
  return categories;
}

function updateSchema(defs) {
  for (const def of defs) schema[def.intl] = discover(def);
  const rows = languages().filter((def) => schema[def.intl]).map(({ intl }) =>
    `  ${JSON.stringify(intl)}: ${JSON.stringify(schema[intl])}`);
  writeFileSync(schemaFile, `{\n${rows.join(',\n')}\n}\n`);
}

/** The keys a language needs: English's, with each plural key in the language's own categories. */
function expectedKeys(en, def) {
  const keys = [];
  for (const [base, { plural }] of groups(en)) {
    if (plural) for (const category of categoriesOf(def)) keys.push(`${base}.${category}`);
    else keys.push(base);
  }
  return keys;
}

function sourceFiles(dir = join(web, 'js'), out = [join(web, 'app.js')]) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) sourceFiles(path, out);
    else if (entry.name.endsWith('.js') && entry.name !== 'i18n.js') out.push(path);
  }
  return out;
}

/** Keys the code asks for: `t('a.b')` calls, and every other string that is a key (message keys kept in tables). */
function usage(en) {
  const bases = new Set([...groups(en).keys()]);
  const used = new Set();
  const missing = [];
  const callPattern = /\b(?:t|tRich|hasMessage)\(\s*(['`])([\w.${}]+)\1/g;
  for (const file of sourceFiles()) {
    const text = readFileSync(file, 'utf8');
    for (const [, , key] of text.matchAll(callPattern)) {
      if (key.includes('${')) {
        const pattern = new RegExp(`^${key.replace(/[.]/g, '\\.').replace(/\$\{[^}]*\}/g, '[\\w.]+')}$`);
        let hit = false;
        for (const base of bases) if (pattern.test(base)) (used.add(base), (hit = true));
        if (!hit) missing.push(`${relative(web, file)}: ${key} (no key matches)`);
      } else if (!bases.has(key)) missing.push(`${relative(web, file)}: ${key}`);
    }
    for (const [, key] of text.matchAll(/'([a-z][\w]*(?:\.[\w]+)+)'/g)) if (bases.has(key)) used.add(key);
    // A key built at run time (`error.${code}`) uses everything under its prefix.
    for (const [, prefix] of text.matchAll(/`([\w.]+\.)\$\{/g)) for (const base of bases) if (base.startsWith(prefix)) used.add(base);
  }
  return { used, missing };
}

async function check() {
  const defs = languages();
  const en = await load('en');
  let problems = 0;
  const report = (text) => (problems += 1, console.log(`  ${text}`));

  // theme-init.js (a classic script) repeats the language list to set <html lang dir> early.
  const early = readFileSync(join(web, 'theme-init.js'), 'utf8');
  for (const def of defs) {
    if (!early.includes(`${/^[a-z]+$/.test(def.code) ? def.code : `'${def.code}'`}: ${def.dir === 'rtl' ? 1 : 0}`)) report(`theme-init.js: ${def.code} (${def.dir}) is missing or wrong in its language list`);
  }

  console.log('Code against en.js');
  const { used, missing } = usage(en);
  for (const m of missing) report(`used but not in en.js: ${m}`);
  const unused = [...groups(en).keys()].filter((base) => !used.has(base));
  if (unused.length) console.log(`  (warning) not found in the code: ${unused.join(', ')}`);

  for (const def of defs) {
    if (def.code === 'en') continue;
    const file = join(localesDir, `${def.code}.js`);
    if (!existsSync(file)) {
      console.log(`${def.code}: missing file (node tools/i18n.mjs add ${def.code})`);
      problems += 1;
      continue;
    }
    const text = readFileSync(file, 'utf8');
    const todo = text.split('\n').filter((line) => keyOfLine(line) && line.includes(TODO)).length;
    const messages = await load(def.code);
    const expected = new Set(expectedKeys(en, def));
    console.log(`${def.code} ${def.name}: ${expected.size - todo}/${expected.size} translated${todo ? `, ${todo} marked TODO` : ''}`);
    for (const key of expected) if (!(key in messages)) report(`${def.code}: missing ${key}`);
    for (const key of Object.keys(messages)) if (!expected.has(key)) report(`${def.code}: unexpected ${key}`);
    for (const key of expected) {
      if (!(key in messages)) continue;
      const [base] = split(key);
      const reference = en[key] ?? en[`${base}.other`] ?? en[`${base}.one`];
      const allowed = new Set([...names(en[`${base}.other`] ?? ''), ...names(en[`${base}.one`] ?? ''), ...names(reference ?? '')]);
      const have = names(messages[key]);
      for (const name of have) if (!allowed.has(name)) report(`${def.code}: ${key} has {${name}}, which English does not`);
      if (key.endsWith('.other') || !split(key)[1]) for (const name of names(reference ?? '')) if (!have.has(name)) report(`${def.code}: ${key} lacks {${name}}`);
    }
  }
  console.log(problems ? `${problems} problem(s)` : 'ok');
  process.exitCode = problems ? 1 : 0;
}

// ----- sync ---------------------------------------------------------------------------

const keyOfLine = (line) => /^\s*'([^']+)'\s*:/.exec(line)?.[1] ?? null;

function header(def) {
  return `// ${def.name} (${def.code}). Translate the text on each line that ends with "// TODO", then delete the
// "// TODO". Keep the keys, the {placeholders} and the one-key-per-line layout.
// Plural keys come in this language's forms: ${categoriesOf(def).join(', ')} (CLDR). Poker notation (BB, blinds
// such as 1/2, card ranks) and brand or room names stay as they are.
// Run \`node web/tools/i18n.mjs check\` before you commit.
`;
}

async function sync(only = null) {
  const defs = languages();
  const source = readFileSync(join(localesDir, 'en.js'), 'utf8').split('\n');
  const start = source.findIndex((line) => line.startsWith('export default {')) + 1;
  const end = source.lastIndexOf('};');
  const body = source.slice(start, end);
  const en = await load('en');
  const grouped = groups(en);
  const enLines = new Map(body.map((line) => [keyOfLine(line), line]).filter(([key]) => key));

  for (const def of defs) {
    if (def.code === 'en' || (only && def.code !== only)) continue;
    const file = join(localesDir, `${def.code}.js`);
    const existing = new Map();
    if (existsSync(file)) for (const line of readFileSync(file, 'utf8').split('\n')) if (keyOfLine(line)) existing.set(keyOfLine(line), line);
    const categories = categoriesOf(def);
    const out = [];
    const done = new Set();
    for (const line of body) {
      const key = keyOfLine(line);
      if (!key) {
        out.push(line);
        continue;
      }
      const [base, category] = split(key);
      const entry = grouped.get(category ? base : key);
      if (!entry?.plural) {
        out.push(existing.get(key) ?? `${line} ${TODO}`);
        continue;
      }
      if (done.has(base)) continue;
      done.add(base);
      for (const wanted of categories) {
        const name = `${base}.${wanted}`;
        const template = enLines.get(name) ?? enLines.get(`${base}.other`);
        out.push(existing.get(name) ?? `${template.replace(`'${base}.other'`, `'${name}'`)} ${TODO}`);
      }
    }
    writeFileSync(file, `${header(def)}export default {\n${out.join('\n')}\n};\n`);
    console.log(`wrote locales/${def.code}.js`);
  }
}

const [command = 'check', arg] = process.argv.slice(2);
if (command === 'check') await check();
else if (command === 'sync') await sync();
else if (command === 'plurals') updateSchema(languages());
else if (command === 'add' && arg) {
  const def = languages().find((language) => language.code === arg);
  if (!def) throw new Error(`Add ${arg} to LOCALES first`);
  if (!schema[def.intl]) updateSchema([def]);
  await sync(arg);
} else console.log('usage: node tools/i18n.mjs check | sync | plurals | add <code>');
