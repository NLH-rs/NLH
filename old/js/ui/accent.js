// The accent colour picker (Profile, "Look and feel"): the room's own accent
// first, then a few presets and a custom colour. Picking one recolours the
// whole UI at once: `setPref('accent', '#rrggbb')` sets the single `--accent-src`
// token every accent shade derives from (core/prefs.js, css/tokens.css), and
// `null` goes back to the room's accent. The picker repaints only its own
// selection, so a native colour dialog stays open while it is dragged.

import { h } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { ACCENTS, isAccent, prefs, setPref } from '../core/prefs.js';
import { room } from '../core/room.js';
import { icon } from './icons.js';

const FALLBACK = { dark: '#d6b26a', light: '#b8893a' };

/** The accent the room itself would show in the current theme. */
function roomAccent() {
  const theme = document.documentElement.dataset.theme === 'light' ? 'light' : 'dark';
  return room.theme[theme]?.accent ?? FALLBACK[theme];
}

export function accentPicker() {
  const root = h('div', { class: 'swatches accent-swatches', role: 'radiogroup', 'aria-label': t('pref.accent') });
  const buttons = ACCENTS.map((preset) =>
    h(
      'button',
      {
        type: 'button',
        role: 'radio',
        class: 'swatch swatch-accent',
        'aria-label': t(`accent.${preset.key}`),
        'data-tip': t(`accent.${preset.key}`),
        vars: { sw: preset.value ?? roomAccent() },
        onclick: () => choose(preset.value),
      },
      icon('check'),
    ),
  );
  const custom = h('input', { type: 'color', role: 'radio', class: 'swatch-input', 'aria-label': t('accent.custom'), value: isAccent(prefs.accent) ? prefs.accent : roomAccent().slice(0, 7) });
  const customLabel = h('label', { class: 'swatch swatch-accent swatch-custom', 'data-tip': t('accent.customTip') }, icon('palette'), icon('check'), custom);
  custom.addEventListener('input', () => choose(custom.value, { fromPicker: true }));
  root.append(...buttons, customLabel);

  function paint() {
    const current = prefs.accent;
    const presetIndex = ACCENTS.findIndex((preset) => preset.value === current);
    buttons.forEach((el, i) => el.setAttribute('aria-checked', String(i === presetIndex)));
    const isCustom = current !== null && presetIndex < 0;
    custom.setAttribute('aria-checked', String(isCustom));
    customLabel.classList.toggle('is-set', isCustom);
    customLabel.style.setProperty('--sw', isCustom ? current : 'transparent');
  }

  function choose(value, { fromPicker = false } = {}) {
    setPref('accent', value);
    if (!fromPicker && value) custom.value = value;
    paint();
  }

  paint();
  return root;
}
