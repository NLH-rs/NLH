// Display preferences: theme (dark/light) and deck (two/four colours),
// applied to <html> before the first paint by theme-init.js.

import { Emitter } from './emitter.js';

const root = document.documentElement;
export const prefsChanged = new Emitter();

function store(key, value) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Storage unavailable: the choice lasts until reload.
  }
}

export const prefs = {
  get theme() {
    return root.dataset.theme === 'light' ? 'light' : 'dark';
  },
  set theme(value) {
    root.dataset.theme = value;
    store('nlh.theme', value);
    document.querySelector('meta[name="theme-color"]')?.setAttribute('content', value === 'light' ? '#eadfcb' : '#1b0f17');
    prefsChanged.emit();
  },
  get deck() {
    return root.dataset.deck === 'four' ? 'four' : 'two';
  },
  set deck(value) {
    root.dataset.deck = value;
    store('nlh.deck', value);
    prefsChanged.emit();
  },
};
