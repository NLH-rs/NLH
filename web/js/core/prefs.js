// Display preferences, stored locally. theme-init.js applies theme, deck and
// felt to <html> before the first paint. A visitor who never chose a theme or
// felt gets the room's defaults (`[room.theme]`).

import { Emitter } from './emitter.js';
import { applyRoomTheme, hasRoomFelt, room, roomChanged } from './room.js';

const root = document.documentElement;
const systemLight = window.matchMedia('(prefers-color-scheme: light)');

export const prefsChanged = new Emitter();

// `handHints`: name the player's own hand on the felt (off: players read their cards themselves).
const DEFAULTS = { theme: 'system', deck: 'two', felt: 'emerald', amounts: 'chips', sound: true, haptics: true, handHints: false };
const BASE_FELTS = ['emerald', 'sapphire', 'burgundy', 'graphite'];
export const CHOICES = {
  theme: ['system', 'dark', 'light'],
  deck: ['two', 'four'],
  felt: BASE_FELTS,
  amounts: ['chips', 'coin', 'bb'],
};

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
    if (typeof DEFAULTS[key] === 'boolean') return raw === 'true';
    const choices = key === 'felt' ? felts() : CHOICES[key];
    return choices.includes(raw) ? raw : fallback(key);
  } catch {
    return fallback(key);
  }
}

function write(key, value) {
  try {
    localStorage.setItem(`nlh.${key}`, String(value));
  } catch {
    // Storage unavailable: the choice lasts until reload.
  }
}

function apply() {
  const theme = prefs.theme === 'system' ? (systemLight.matches ? 'light' : 'dark') : prefs.theme;
  root.dataset.theme = theme;
  root.dataset.deck = prefs.deck;
  root.dataset.felt = prefs.felt;
  applyRoomTheme(theme, prefs.felt);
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
