// The language picker (Profile, "Look and feel"): one radio chip per language,
// named in its own language (and script) so a visitor can find theirs
// whatever the page currently says. Choosing one switches at once
// (`setLocale`); the shell then rebuilds the screen, so the picker is built
// again with the new language selected (`data-focus-key` keeps keyboard focus
// on it).

import { h } from '../core/dom.js';
import { LOCALES, locale, setLocale, t } from '../core/i18n.js';
import { toast } from './components.js';

export function languagePicker() {
  const current = locale();
  const root = h('div', { class: 'lang-grid', role: 'radiogroup', 'aria-label': t('pref.language') });
  const buttons = LOCALES.map((def) =>
    h(
      'button',
      {
        type: 'button',
        role: 'radio',
        class: 'chip lang-chip',
        // Each name is its own language and direction: it reads (and is read aloud) correctly in any page.
        lang: def.code,
        dir: def.dir,
        'aria-checked': String(def.code === current),
        tabindex: def.code === current ? '0' : '-1',
        dataset: { focusKey: `lang-${def.code}` },
        onclick: () => choose(def.code),
      },
      h('span', { class: 'chip-label' }, def.name),
    ),
  );
  root.append(...buttons);

  async function choose(code) {
    if (code === locale()) return;
    // The shell rebuilds the screen on success, and this picker with it.
    if ((await setLocale(code)) !== code) toast(t('pref.languageFailed'), { kind: 'error' });
  }

  // Arrow keys move through the group (one tab stop), like any radio group.
  root.addEventListener('keydown', (event) => {
    // In a right-to-left page the right arrow goes to the previous language.
    const side = document.documentElement.dir === 'rtl' ? -1 : 1;
    const step = { ArrowRight: side, ArrowLeft: -side, ArrowDown: 1, ArrowUp: -1 }[event.key];
    const home = event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : null;
    if (step === undefined && home === null) return;
    event.preventDefault();
    const index = buttons.indexOf(document.activeElement);
    const next = home ?? (index + step + buttons.length) % buttons.length;
    for (const [i, button] of buttons.entries()) button.tabIndex = i === next ? 0 : -1;
    buttons[next].focus();
  });
  return root;
}
