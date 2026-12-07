// Display preferences, stored locally. theme-init.js applies theme, deck and
// felt to <html> before the first paint.

import { Emitter } from './emitter.js';

const root = document.documentElement;
const systemLight = window.matchMedia('(prefers-color-scheme: light)');

export const prefsChanged = new Emitter();

const DEFAULTS = { theme: 'system', deck: 'two', felt: 'emerald', amounts: 'chips', sound: true, haptics: true };
export const CHOICES = {
  theme: ['system', 'dark', 'light'],
  deck: ['two', 'four'],
  felt: ['emerald', 'sapphire', 'burgundy', 'graphite'],
  amounts: ['chips', 'coin', 'bb'],
};

function read(key) {
  try {
    const raw = localStorage.getItem(`nlh.${key}`);
    if (raw === null) return DEFAULTS[key];
    if (typeof DEFAULTS[key] === 'boolean') return raw === 'true';
    return CHOICES[key].includes(raw) ? raw : DEFAULTS[key];
  } catch {
    return DEFAULTS[key];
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
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', theme === 'light' ? '#f1ebdf' : '#0a0e17');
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

apply();
