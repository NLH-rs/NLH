// Internationalization: the active language, message lookup with named
// placeholders and plurals, and the locale-aware Intl formatters. See "Languages"
// in web/README.md for how to add strings and languages.
//
//   t('lobby.title')                              -> "Cash games"
//   t('lobby.seats', { count: 3 })                -> "3 open seats" (plural forms: `lobby.seats.one`, `.other`, ...)
//   t('auth.returns', { host: 'example.com' })    -> "Returns you to example.com"
//   tRich('x.line', { link: h('a', ...) })        -> ['See ', <a>, ' for details'] (placeholders that are DOM nodes)
//
//   setLocale('fa')   loads /locales/fa.js, switches, sets <html lang dir>, saves the choice
//   localeChanged     an Emitter: fires after every switch (the app shell remounts the screen)
//
// English (`locales/en.js`) is always loaded and is the fallback for any key a
// language lacks. The chosen language is read before anything paints: this
// module awaits its locale file at the top level, so no screen ever renders in
// English first. `theme-init.js` sets <html lang dir> even earlier and starts
// the locale file's download (a modulepreload hint).

import en from '../../locales/en.js';
import { Emitter } from './emitter.js';

/**
 * The supported languages. `name` is the endonym shown in the picker. `dir` is
 * the writing direction. `intl` is the BCP 47 tag handed to `Intl` (it differs
 * from `code` only to name the script or region precisely). Numbers are set in
 * Latin digits in every language (see `NUMBERING`).
 */
export const LOCALES = [
  { code: 'de', name: 'Deutsch', dir: 'ltr', intl: 'de' },
  { code: 'fr', name: 'Français', dir: 'ltr', intl: 'fr' },
  { code: 'it', name: 'Italiano', dir: 'ltr', intl: 'it' },
  { code: 'ja', name: '日本語', dir: 'ltr', intl: 'ja' },
  { code: 'ko', name: '한국어', dir: 'ltr', intl: 'ko' },
  { code: 'nl', name: 'Nederlands', dir: 'ltr', intl: 'nl' },
  { code: 'tr', name: 'Türkçe', dir: 'ltr', intl: 'tr' },
  { code: 'en', name: 'English', dir: 'ltr', intl: 'en' },
  { code: 'vi', name: 'Tiếng Việt', dir: 'ltr', intl: 'vi' },
  { code: 'pt-BR', name: 'Português (Brasil)', dir: 'ltr', intl: 'pt-BR' },
  { code: 'id', name: 'Bahasa Indonesia', dir: 'ltr', intl: 'id' },
  { code: 'zh-CN', name: '简体中文', dir: 'ltr', intl: 'zh-CN' },
  { code: 'fa', name: 'فارسی', dir: 'rtl', intl: 'fa' },
  { code: 'hi', name: 'हिन्दी', dir: 'ltr', intl: 'hi' },
  { code: 'ur', name: 'اردو', dir: 'rtl', intl: 'ur' },
  { code: 'uk', name: 'Українська', dir: 'ltr', intl: 'uk' },
  { code: 'ru', name: 'Русский', dir: 'ltr', intl: 'ru' },
  { code: 'es', name: 'Español', dir: 'ltr', intl: 'es' },
  { code: 'tl', name: 'Tagalog', dir: 'ltr', intl: 'tl' },
  { code: 'bn', name: 'বাংলা', dir: 'ltr', intl: 'bn' },
];

export const DEFAULT_LOCALE = 'en';
const STORAGE_KEY = 'nlh.lang';

/**
 * The numbering system of every number and date: amounts, stakes, hand numbers
 * and cards share one script, and typed amounts are read in it. Change it to
 * `null` to let each language use its own digits (Persian, Bengali).
 */
const NUMBERING = 'latn';

const root = document.documentElement;
const byCode = new Map(LOCALES.map((l) => [l.code.toLowerCase(), l]));

/** Languages the browser reports that map onto one of ours. */
const ALIASES = { zh: 'zh-CN', pt: 'pt-BR', fil: 'tl', in: 'id' };

/** The supported locale for a BCP 47 tag ("pt-PT" -> pt-BR, "zh-Hans-CN" -> zh-CN), or null. */
export function match(tag) {
  const lower = String(tag ?? '').toLowerCase();
  if (byCode.has(lower)) return byCode.get(lower).code;
  const language = lower.split('-')[0];
  if (byCode.has(language)) return byCode.get(language).code;
  return ALIASES[language] ?? null;
}

function stored() {
  try {
    return match(localStorage.getItem(STORAGE_KEY));
  } catch {
    return null;
  }
}

/** The visitor's saved choice, else the first of the browser's languages we speak, else English. */
export function negotiate() {
  const saved = stored();
  if (saved) return saved;
  for (const tag of navigator.languages ?? [navigator.language]) {
    const found = match(tag);
    if (found) return found;
  }
  return DEFAULT_LOCALE;
}

// ----- catalogs ---------------------------------------------------------------------

/** Namespaced objects become dotted keys: `{ lobby: { title: 'x' } }` is `lobby.title`. */
function flatten(object, prefix = '', out = {}) {
  for (const [key, value] of Object.entries(object)) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (value !== null && typeof value === 'object') flatten(value, path, out);
    else out[path] = String(value);
  }
  return out;
}

const catalogs = new Map([[DEFAULT_LOCALE, flatten(en)]]);

/** Loads a language's catalog (once). A file that cannot load leaves English in charge. */
async function load(code) {
  if (catalogs.has(code)) return true;
  try {
    const module = await import(`../../locales/${code}.js`);
    catalogs.set(code, flatten(module.default));
    return true;
  } catch (error) {
    console.warn(`[i18n] could not load the ${code} messages; showing English`, error);
    return false;
  }
}

let active = DEFAULT_LOCALE;
let activeDef = byCode.get('en');
let formats = new Map();
let rules = new Map();

export const localeChanged = new Emitter();
let switching = 0;

/** The active locale's code ("pt-BR"). */
export const locale = () => active;
/** The active locale's writing direction. */
export const direction = () => activeDef.dir;
/** The tag to give `Intl` constructors: the active language with the app's numbering system. */
export const intlLocale = () => (NUMBERING ? `${activeDef.intl}-u-nu-${NUMBERING}` : activeDef.intl);

function apply(def) {
  active = def.code;
  activeDef = def;
  formats = new Map();
  rules = new Map();
  root.lang = def.code;
  root.dir = def.dir;
}

/**
 * Switches language: loads its catalog, repaints the document's `lang` and
 * `dir`, saves the choice (unless `persist: false`, for a temporary switch)
 * and fires `localeChanged`. Resolves to the code that is active afterwards:
 * the requested one, or the previous one when its file could not be loaded.
 */
export async function setLocale(code, { persist = true } = {}) {
  const found = match(code);
  if (!found) throw new RangeError(`Unsupported locale: ${code}`);
  const ticket = (switching += 1);
  // A catalog that cannot load changes nothing; a later request supersedes this one.
  if (!(await load(found)) || ticket !== switching) return active;
  const def = byCode.get(found.toLowerCase());
  if (persist) {
    try {
      localStorage.setItem(STORAGE_KEY, def.code);
    } catch {
      // Storage unavailable: the choice lasts until reload.
    }
  }
  if (def.code === active) return active;
  apply(def);
  localeChanged.emit(active);
  return active;
}

// ----- messages ---------------------------------------------------------------------

const warned = new Set();

function category(code, count) {
  let rule = rules.get(code);
  if (!rule) rules.set(code, (rule = new Intl.PluralRules(byCode.get(code.toLowerCase()).intl)));
  return rule.select(count);
}

/**
 * The message for `key` in `code`'s catalog. A key with plural forms is
 * `key.zero|one|two|few|many|other` (CLDR categories): the one for `count`
 * wins, then `key.other`, then a plain `key`.
 */
function lookup(code, key, count) {
  const catalog = catalogs.get(code);
  if (!catalog) return undefined;
  if (count !== null) return catalog[`${key}.${category(code, count)}`] ?? catalog[`${key}.other`] ?? catalog[key];
  return catalog[key] ?? catalog[`${key}.other`];
}

function message(key, params) {
  const count = typeof params?.count === 'number' || typeof params?.count === 'bigint' ? Number(params.count) : null;
  let text = lookup(active, key, count);
  // A language without the key (or without this plural form) falls back to English.
  if (text === undefined && active !== DEFAULT_LOCALE) text = lookup(DEFAULT_LOCALE, key, count);
  if (text === undefined) {
    if (!warned.has(key)) {
      warned.add(key);
      console.warn(`[i18n] missing key: ${key}`);
    }
    return key;
  }
  return text;
}

/** A number as the placeholder shows it: grouped for the active language. */
const shown = (value) => (typeof value === 'number' || typeof value === 'bigint' ? numberFormat().format(value) : String(value));

const PLACEHOLDER = /\{(\w+)\}/g;

/**
 * The text of `key`, with `{name}` placeholders filled from `params` (numbers
 * are formatted for the language). `count` also chooses the plural form.
 * An unknown key is reported once in the console and returns the key itself.
 */
export function t(key, params) {
  const text = message(key, params);
  if (!params) return text;
  return text.replace(PLACEHOLDER, (whole, name) => (name in params ? shown(params[name]) : whole));
}

/**
 * Like `t`, for a message with DOM nodes in it (a link, a bold name): returns
 * an array of strings and the nodes, ready for `h(tag, props, ...)` children.
 */
export function tRich(key, params = {}) {
  const parts = message(key, params).split(/\{(\w+)\}/);
  // split() puts the captured placeholder names at the odd positions.
  return parts
    .map((part, i) => (i % 2 === 0 ? part : part in params ? (params[part] instanceof Node ? params[part] : shown(params[part])) : `{${part}}`))
    .filter((part) => part !== '');
}

/** Whether `key` exists in English (the reference catalog). */
export const hasMessage = (key) => lookup(DEFAULT_LOCALE, key, null) !== undefined || lookup(DEFAULT_LOCALE, key, 1) !== undefined;

// ----- Intl formatters, for the active locale ---------------------------------------

function memo(kind, Constructor, options) {
  const id = `${kind}:${JSON.stringify(options ?? null)}`;
  let format = formats.get(id);
  if (!format) formats.set(id, (format = new Constructor(intlLocale(), options)));
  return format;
}

/** `Intl.NumberFormat` for the active language (cached; discarded when the language changes). */
export const numberFormat = (options) => memo('number', Intl.NumberFormat, options);
/** `Intl.DateTimeFormat` for the active language. */
export const dateFormat = (options) => memo('date', Intl.DateTimeFormat, options);
/** `Intl.RelativeTimeFormat` for the active language. */
export const relativeFormat = (options) => memo('relative', Intl.RelativeTimeFormat, options);
/** `Intl.ListFormat` for the active language. */
export const listFormat = (options) => memo('list', Intl.ListFormat, options);
/** `Intl.Collator`: compare names and symbols the way the active language sorts them. */
export const collator = (options) => memo('collator', Intl.Collator, options);

// ----- start ------------------------------------------------------------------------

// Top-level await: every module that imports this one starts with the right
// language loaded (a file that fails to load leaves English).
{
  const wanted = negotiate();
  apply(byCode.get((wanted !== DEFAULT_LOCALE && (await load(wanted)) ? wanted : DEFAULT_LOCALE).toLowerCase()));
}
