// Display preferences, stored locally. theme-init.js applies theme, deck,
// felt and accent to <html> before the first paint. A visitor who never chose
// a theme, felt or accent gets the room's defaults (`[room.theme]`).

import { Emitter } from './emitter.js';
import { applyRoomTheme, hasRoomFelt, room, roomChanged } from './room.js';

const root = document.documentElement;
const systemLight = window.matchMedia('(prefers-color-scheme: light)');

export const prefsChanged = new Emitter();

// `handHints`: name the player's own hand on the felt (off: players read their cards themselves).
const DEFAULTS = { theme: 'system', deck: 'two', felt: 'emerald', accent: null, amounts: 'chips', sound: true, haptics: true, handHints: false };
const BASE_FELTS = ['emerald', 'sapphire', 'burgundy', 'graphite'];
export const CHOICES = {
  theme: ['system', 'dark', 'light'],
  deck: ['two', 'four'],
  felt: BASE_FELTS,
  amounts: ['chips', 'coin', 'bb'],
};

/**
 * Accent presets (their names are `accent.<key>` in the locale files): the first (null) is the room's own accent. A visitor may
 * also pick any colour (`#rrggbb`). The values are sources: css/tokens.css
 * derives every shade, and keeps each readable in the dark and light themes.
 */
export const ACCENTS = [
  { key: 'room', value: null },
  { key: 'azure', value: '#4f8cff' },
  { key: 'violet', value: '#9b7bff' },
  { key: 'rose', value: '#ec5f8c' },
  { key: 'coral', value: '#f0814a' },
  { key: 'emerald', value: '#35c487' },
  { key: 'teal', value: '#2bb5c4' },
  { key: 'slate', value: '#9aa7bd' },
];
const HEX = /^#[0-9a-f]{6}$/i;
export const isAccent = (value) => typeof value === 'string' && HEX.test(value);

/** Felt choices: the four built-in felts and, when the room defines one, its own. */
export const felts = () => (hasRoomFelt() ? ['room', ...BASE_FELTS] : BASE_FELTS);

function fallback(key) {
  if (key === 'theme' && CHOICES.theme.includes(room.theme.default)) return room.theme.default;
  if (key === 'felt' && felts().includes(room.theme.felt)) return room.theme.felt;
  return DEFAULTS[key];
}

function read(key) {
  try {
    const raw = localStorage.getItem(`nlh.${key}`);
    if (raw === null) return fallback(key);
    if (key === 'accent') return isAccent(raw) ? raw.toLowerCase() : null;
    if (typeof DEFAULTS[key] === 'boolean') return raw === 'true';
    const choices = key === 'felt' ? felts() : CHOICES[key];
    return choices.includes(raw) ? raw : fallback(key);
  } catch {
    return fallback(key);
  }
}

function write(key, value) {
  try {
    // An unset choice (null) goes back to the room's default.
    if (value === null) localStorage.removeItem(`nlh.${key}`);
    else localStorage.setItem(`nlh.${key}`, String(value));
  } catch {
    // Storage unavailable: the choice lasts until reload.
  }
}

function apply() {
  const theme = prefs.theme === 'system' ? (systemLight.matches ? 'light' : 'dark') : prefs.theme;
  root.dataset.theme = theme;
  root.dataset.deck = prefs.deck;
  root.dataset.felt = prefs.felt;
  applyRoomTheme(theme, prefs.felt, prefs.accent);
  const bg = getComputedStyle(root).getPropertyValue('--bg').trim();
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', bg || (theme === 'light' ? '#f1ebdf' : '#0a0e17'));
}

export const prefs = { ...Object.fromEntries(Object.keys(DEFAULTS).map((k) => [k, read(k)])) };

export function setPref(key, value) {
  prefs[key] = value;
  write(key, value);
  apply();
  prefsChanged.emit(key);
}

systemLight.addEventListener('change', () => {
  if (prefs.theme === 'system') {
    apply();
    prefsChanged.emit('theme');
  }
});

// The room arrived or changed: re-read the choices that fall back to its defaults.
roomChanged.on(() => {
  prefs.theme = read('theme');
  prefs.felt = read('felt');
  apply();
  prefsChanged.emit('theme');
});

apply();
