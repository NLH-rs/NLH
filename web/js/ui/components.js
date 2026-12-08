// Reusable controls. None of them is a modal or a <select>: choices among
// many items (tokens, networks) are inline chips or a searchable combobox
// over a virtual list, so 1,000 tokens render only the rows in view.

import { h, s, render, vars } from '../core/dom.js';
import { assetLabel, assetSearchText, chipsFromToken, fmtInt, hue, isOnchain, networkOf, tokenAmount } from '../core/format.js';
import { icon } from './icons.js';

// ----- toasts --------------------------------------------------------------------

const FRIENDLY = {
  network: 'The poker room cannot be reached. Check your connection.',
  insufficient_funds: 'Not enough balance for that.',
  rate_limited: 'Too many requests. Wait a moment and try again.',
  table_full: 'That table just filled up.',
  seat_unavailable: 'That seat was just taken. Pick another one.',
  already_seated: 'You are already seated in this game.',
  table_limit: 'You are at the most tables one account may play at once.',
  same_address: 'Another account from your network is already in this game.',
  not_your_turn: 'It is not your turn any more.',
  tournament_full: 'The tournament is full.',
  wrong_phase: 'Registration for this tournament is closed.',
  capacity: 'The room is at capacity right now. Try again shortly.',
  name_taken: 'That name is taken. Try another one.',
  altcha_required: 'Verification is needed. Try again.',
  altcha_invalid: 'The verification expired. Try again.',
  busy: 'The room is busy right now. Try again in a moment.',
  notes_limit: 'You have reached the most notes one account may keep. Delete one first.',
  player_not_found: 'That player does not exist.',
};

export function errorText(error) {
  if (!error) return 'Something went wrong.';
  return FRIENDLY[error.code] ?? error.message ?? String(error);
}

let toastRegion = null;

export function toast(message, { kind = 'info', timeout = kind === 'error' ? 6000 : 3500 } = {}) {
  toastRegion ??= document.getElementById('toasts');
  const el = h(
    'div',
    { class: `toast toast-${kind}`, role: kind === 'error' ? 'alert' : 'status' },
    icon(kind === 'error' ? 'info' : kind === 'success' ? 'check' : 'spark'),
    h('span', null, message),
  );
  const close = () => {
    el.classList.add('leaving');
    setTimeout(() => el.remove(), 250);
  };
  el.addEventListener('click', close);
  toastRegion.append(el);
  setTimeout(close, timeout);
}

export const notify = (message) => toast(message, { kind: 'success' });
export const fail = (error) => toast(errorText(error), { kind: 'error' });

/** Runs `task` with `button` busy and reports any error as a toast. */
export async function busy(button, task) {
  if (button) {
    button.disabled = true;
    button.classList.add('is-busy');
  }
  try {
    return await task();
  } catch (error) {
    fail(error);
    return undefined;
  } finally {
    if (button) {
      button.disabled = false;
      button.classList.remove('is-busy');
    }
  }
}

// ----- identity --------------------------------------------------------------------

export function initials(label) {
  const words = String(label).replace(/[^\p{L}\p{N} ]/gu, '').trim().split(/\s+/).filter(Boolean);
  if (words.length > 1) return (words[0][0] + words[1][0]).toUpperCase();
  return (words[0] ?? '?').slice(0, 2).toUpperCase();
}

export function avatar(label, seed = label, className = '') {
  return h('span', { class: `avatar ${className}`, 'aria-hidden': 'true', vars: { hue: hue(seed) } }, initials(label));
}

/** A round token mark with a corner badge for its network. */
export function tokenMark(asset, className = '') {
  const symbol = asset?.symbol ?? '?';
  return h(
    'span',
    { class: `token-mark ${className}`, 'aria-hidden': 'true', vars: { hue: hue(symbol) } },
    h('span', { class: 'tm-symbol' }, symbol.slice(0, symbol.length > 4 ? 3 : 4)),
    asset?.chain
      ? h('span', { class: 'tm-chain', vars: { hue: hue(asset.chain) } }, asset.chain.slice(0, 1))
      : null,
  );
}

// ----- chips, segments, search -------------------------------------------------------

/**
 * A row of filter chips that scrolls sideways. `items`: [{ key, label, count? }].
 * Calls `onChange(key)`. The caller re-renders with the new value.
 */
export function chips({ items, value, onChange, label, className = '' }) {
  return h(
    'div',
    { class: `chips ${className}`, role: 'radiogroup', 'aria-label': label },
    items.map((item) =>
      h(
        'button',
        {
          type: 'button',
          class: 'chip',
          role: 'radio',
          'aria-checked': String(item.key === value),
          onclick: () => item.key !== value && onChange(item.key),
        },
        item.icon ? icon(item.icon) : null,
        h('span', null, item.label),
        item.count !== undefined ? h('span', { class: 'chip-count' }, fmtInt(item.count)) : null,
      ),
    ),
  );
}

/** Tabs: `items` [{ key, label, icon? }]. */
export function segmented({ items, value, onChange, label, className = '' }) {
  const el = h('div', { class: `segmented ${className}`, role: 'tablist', 'aria-label': label });
  for (const item of items) {
    el.append(
      h(
        'button',
        {
          type: 'button',
          role: 'tab',
          'aria-selected': String(item.key === value),
          tabindex: item.key === value ? '0' : '-1',
          onclick: () => item.key !== value && onChange(item.key),
        },
        item.icon ? icon(item.icon) : null,
        h('span', null, item.label),
        item.badge ? h('span', { class: 'seg-badge' }, item.badge) : null,
      ),
    );
  }
  el.addEventListener('keydown', (event) => {
    if (event.key !== 'ArrowRight' && event.key !== 'ArrowLeft') return;
    const index = items.findIndex((i) => i.key === value);
    const next = items[(index + (event.key === 'ArrowRight' ? 1 : items.length - 1)) % items.length];
    onChange(next.key);
  });
  return el;
}

export function searchField({ placeholder, value = '', onInput, label = placeholder, className = '' }) {
  const input = h('input', {
    type: 'search',
    class: 'search-input',
    placeholder,
    'aria-label': label,
    value,
    autocomplete: 'off',
    spellcheck: 'false',
    enterkeyhint: 'search',
  });
  input.addEventListener('input', () => onInput(input.value.trim().toLowerCase()));
  return h('label', { class: `search ${className}` }, icon('search'), input);
}

/** A switch (checkbox with role=switch). */
export function toggle({ label, checked, onChange, hint }) {
  const input = h('input', { type: 'checkbox', role: 'switch', checked });
  input.addEventListener('change', () => onChange(input.checked));
  return h(
    'label',
    { class: 'toggle' },
    h('span', { class: 'toggle-text' }, h('span', null, label), hint ? h('small', null, hint) : null),
    input,
    h('span', { class: 'toggle-track', 'aria-hidden': 'true' }, h('span', { class: 'toggle-thumb' })),
  );
}

// ----- virtual list ------------------------------------------------------------------

/**
 * Renders only the rows in view (plus a margin). Rows have a fixed height in
 * CSS pixels; `renderRow(item, index)` returns an element.
 */
export class VirtualList {
  #items = [];
  #first = -1;
  #last = -1;

  constructor({ rowHeight, renderRow, className = '', label, empty = null, role = 'list' }) {
    this.rowHeight = rowHeight;
    this.renderRow = renderRow;
    this.empty = empty;
    this.spacer = h('div', { class: 'vl-spacer' });
    this.window = h('div', { class: 'vl-window', role });
    this.el = h('div', { class: `vlist ${className}`, 'aria-label': label }, this.spacer, this.window);
    this.el.addEventListener('scroll', () => this.#paint(), { passive: true });
    new ResizeObserver(() => this.#paint(true)).observe(this.el);
  }

  setItems(items) {
    this.#items = items;
    this.spacer.style.setProperty('height', `${items.length * this.rowHeight}px`);
    if (this.el.scrollTop > items.length * this.rowHeight) this.el.scrollTop = 0;
    this.#paint(true);
  }

  get items() {
    return this.#items;
  }

  scrollToIndex(index) {
    const top = index * this.rowHeight;
    const bottom = top + this.rowHeight;
    if (top < this.el.scrollTop) this.el.scrollTop = top;
    else if (bottom > this.el.scrollTop + this.el.clientHeight) this.el.scrollTop = bottom - this.el.clientHeight;
    this.#paint(true);
  }

  #paint(force = false) {
    const viewport = this.el.clientHeight || 400;
    const overscan = 6;
    const first = Math.max(0, Math.floor(this.el.scrollTop / this.rowHeight) - overscan);
    const last = Math.min(this.#items.length, Math.ceil((this.el.scrollTop + viewport) / this.rowHeight) + overscan);
    if (!force && first === this.#first && last === this.#last) return;
    this.#first = first;
    this.#last = last;
    this.window.style.setProperty('transform', `translateY(${first * this.rowHeight}px)`);
    const rows = [];
    for (let i = first; i < last; i += 1) {
      const row = this.renderRow(this.#items[i], i);
      row.setAttribute('role', row.getAttribute('role') ?? 'listitem');
      row.style.setProperty('height', `${this.rowHeight}px`);
      rows.push(row);
    }
    if (this.#items.length === 0 && this.empty) rows.push(this.empty());
    render(this.window, rows);
  }
}

// ----- token combobox -----------------------------------------------------------------

const COMBO_ROW = 56;
const COMBO_MAX = COMBO_ROW * 6.5; // the half row says the list scrolls

/** Pixels at the bottom of the viewport covered by a floating dock. */
function bottomObstruction() {
  const dock = document.querySelector('.dock');
  if (!dock || getComputedStyle(dock).position !== 'fixed') return 0;
  return Math.max(0, window.innerHeight - dock.getBoundingClientRect().top);
}

/** A token with its network as a small chip. */
const networkChip = (asset) => h('span', { class: 'net-chip', vars: { hue: hue(networkOf(asset)) } }, networkOf(asset));

/** The token's balance as a person reads it: token units, with chips below. */
function balanceText(asset, chipsHeld) {
  return isOnchain(asset) ? [tokenAmount(chipsHeld, asset), `${fmtInt(chipsHeld)} chips`] : [fmtInt(chipsHeld), 'play chips'];
}

/**
 * An inline, searchable asset chooser: an ARIA combobox (typing filters,
 * arrows move, Enter picks, Escape closes) over a virtual listbox. Each
 * option shows the token, its network and the balance. The list is sized to
 * fit the space left in the viewport above the dock, opening upwards when
 * there is more room there, and closes on an outside tap.
 * `balanceOf(id)` orders and annotates the candidate `assets`.
 */
export function assetCombobox({ assets, value, onPick, balanceOf = () => 0, label = 'Token', placeholder = 'Search token or network' }) {
  const id = `cb-${Math.random().toString(36).slice(2, 8)}`;
  let query = '';
  let active = 0;
  let open = false;
  const ordered = () =>
    assets
      .filter((a) => !query || assetSearchText(a).includes(query))
      .sort((a, b) => (balanceOf(b.id) > 0) - (balanceOf(a.id) > 0) || a.symbol.localeCompare(b.symbol) || networkOf(a).localeCompare(networkOf(b)));

  const list = new VirtualList({
    rowHeight: COMBO_ROW,
    className: 'cb-list',
    label,
    role: 'presentation',
    renderRow: (asset, index) => {
      const chipsHeld = balanceOf(asset.id);
      const [amount, sub] = balanceText(asset, chipsHeld);
      return h(
        'div',
        {
          class: `cb-option${index === active ? ' active' : ''}${asset.id === value ? ' chosen' : ''}${chipsHeld > 0 ? '' : ' zero'}`,
          role: 'option',
          id: `${id}-${index}`,
          'aria-selected': String(asset.id === value),
          'aria-setsize': String(list.items.length),
          'aria-posinset': String(index + 1),
          onclick: () => choose(asset, { keepFocus: false }),
          onpointermove: (event) => event.pointerType === 'mouse' && index !== active && setActive(index),
        },
        tokenMark(asset),
        h('span', { class: 'cb-name' }, h('strong', null, asset.symbol), networkChip(asset)),
        h('span', { class: 'cb-balance' }, h('strong', null, amount), h('small', null, sub)),
        h('span', { class: 'cb-check' }, asset.id === value ? icon('check') : null),
      );
    },
    empty: () => h('div', { class: 'cb-empty' }, 'No token matches.'),
  });

  const current = () => assets.find((a) => a.id === value) ?? null;
  const input = h('input', {
    type: 'text',
    role: 'combobox',
    'aria-haspopup': 'listbox',
    'aria-expanded': 'false',
    'aria-controls': `${id}-list`,
    'aria-autocomplete': 'list',
    'aria-label': label,
    placeholder,
    autocomplete: 'off',
    autocapitalize: 'off',
    spellcheck: 'false',
    enterkeyhint: 'search',
  });
  list.el.id = `${id}-list`;
  list.el.setAttribute('role', 'listbox');
  const shown = h('span', { class: 'cb-current' });
  const panel = h('div', { class: 'cb-panel', hidden: true }, list.el);
  const field = h('div', { class: 'cb-field' }, shown, input, icon('down'));
  const root = h('div', { class: 'combobox' }, field, panel);
  // Dragging the list's scrollbar or tapping its padding must not blur the input.
  panel.addEventListener('mousedown', (event) => event.preventDefault());

  function paintCurrent() {
    const asset = current();
    render(
      shown,
      asset
        ? [tokenMark(asset), h('span', { class: 'cb-name' }, h('strong', null, asset.symbol), networkChip(asset)), h('span', { class: 'cb-balance' }, h('strong', null, balanceText(asset, balanceOf(asset.id))[0]))]
        : h('span', { class: 'muted' }, 'Choose a token'),
    );
    input.setAttribute('aria-label', asset ? `${label}: ${assetLabel(asset)}` : label);
    root.classList.toggle('has-value', Boolean(asset));
  }

  /** Sizes the list to the room in the viewport and picks the side with more. */
  function place() {
    const rect = field.getBoundingClientRect();
    const viewport = window.visualViewport;
    const top = viewport?.offsetTop ?? 0;
    const bottom = top + (viewport?.height ?? window.innerHeight) - bottomObstruction();
    const below = bottom - rect.bottom - 12;
    const above = rect.top - top - 12;
    const wanted = Math.max(1, list.items.length) * COMBO_ROW;
    const up = below < Math.min(wanted, COMBO_ROW * 3) && above > below;
    const room = Math.max(COMBO_ROW * 2, Math.min(up ? above : below, COMBO_MAX));
    panel.classList.toggle('up', up);
    panel.style.setProperty('--cb-h', `${Math.round(Math.min(wanted, room))}px`);
  }

  function refresh() {
    const items = ordered();
    active = Math.min(active, Math.max(0, items.length - 1));
    list.setItems(items);
    place();
    input.setAttribute('aria-activedescendant', items.length ? `${id}-${active}` : '');
  }

  function setActive(index) {
    active = index;
    list.scrollToIndex(active);
    input.setAttribute('aria-activedescendant', `${id}-${active}`);
    for (const row of list.window.children) row.classList.toggle('active', row.id === `${id}-${active}`);
  }

  const outside = (event) => {
    if (!root.contains(event.target)) setOpen(false);
  };

  function setOpen(next) {
    if (next === open) return;
    open = next;
    panel.hidden = !next;
    root.classList.toggle('open', next);
    input.setAttribute('aria-expanded', String(next));
    if (next) {
      const chosen = ordered().findIndex((a) => a.id === value);
      active = Math.max(0, chosen);
      refresh();
      list.scrollToIndex(active);
      input.setAttribute('aria-activedescendant', `${id}-${active}`);
      document.addEventListener('pointerdown', outside, true);
      window.addEventListener('resize', place);
    } else {
      input.value = '';
      query = '';
      input.removeAttribute('aria-activedescendant');
      document.removeEventListener('pointerdown', outside, true);
      window.removeEventListener('resize', place);
    }
  }

  function choose(asset, { keepFocus }) {
    value = asset.id;
    paintCurrent();
    setOpen(false);
    if (!keepFocus) input.blur();
    onPick(asset);
  }

  input.addEventListener('focus', () => setOpen(true));
  input.addEventListener('click', () => setOpen(true));
  input.addEventListener('blur', () => setOpen(false));
  input.addEventListener('input', () => {
    query = input.value.trim().toLowerCase();
    active = 0;
    refresh();
  });
  input.addEventListener('keydown', (event) => {
    const count = list.items.length;
    const move = { ArrowDown: 1, ArrowUp: -1, PageDown: 5, PageUp: -5 }[event.key];
    if (move !== undefined) {
      event.preventDefault();
      if (!open) setOpen(true);
      else if (count) setActive(Math.abs(move) === 1 ? (active + move + count) % count : Math.min(count - 1, Math.max(0, active + move)));
    } else if ((event.key === 'Home' || event.key === 'End') && open && count) {
      event.preventDefault();
      setActive(event.key === 'Home' ? 0 : count - 1);
    } else if (event.key === 'Enter' && open) {
      event.preventDefault();
      if (list.items[active]) choose(list.items[active], { keepFocus: true });
    } else if (event.key === 'Escape' && open) {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
    }
  });
  paintCurrent();
  return {
    el: root,
    setAssets(next) {
      assets = next;
      paintCurrent();
      if (open) refresh();
    },
  };
}

// ----- amounts ------------------------------------------------------------------------

/**
 * Slider, steppers and an exact field for a chip amount in [min, max].
 * `presets`: [{ label, value }] quick picks. Shows the token value.
 */
export function amountControl({ min, max, value, step = 1, asset = null, presets = [], label = 'Amount', onChange = () => {}, unitLabel = 'chips' }) {
  let current = clamp(value ?? min);
  const range = h('input', { type: 'range', class: 'ac-range', min: String(min), max: String(max), step: String(step), value: String(current), 'aria-label': label });
  const field = h('input', { type: 'text', inputmode: 'numeric', class: 'ac-field', 'aria-label': `${label} in ${unitLabel}`, value: String(current), autocomplete: 'off' });
  const token = h('span', { class: 'ac-token' });
  const presetRow = h('div', { class: 'ac-presets' });

  function clamp(v) {
    const n = Math.round(Number(v) / step) * step;
    if (!Number.isFinite(n)) return min;
    return Math.min(max, Math.max(min, n));
  }

  function paint() {
    range.value = String(current);
    if (document.activeElement !== field) field.value = String(current);
    const span = max - min || 1;
    vars(range, { fill: `${((current - min) / span) * 100}%` });
    token.textContent = isOnchain(asset) ? `About ${tokenAmount(current, asset)} ${asset.symbol}` : `${fmtInt(current)} ${unitLabel}`;
    for (const b of presetRow.children) b.setAttribute('aria-pressed', String(Number(b.dataset.value) === current));
  }

  function set(v, notify = true) {
    current = clamp(v);
    paint();
    if (notify) onChange(current);
  }

  range.addEventListener('input', () => set(range.value));
  field.addEventListener('input', () => {
    const digits = field.value.replace(/[^\d]/g, '');
    if (digits && Number(digits) >= min && Number(digits) <= max) set(digits);
  });
  field.addEventListener('blur', () => set(field.value.replace(/[^\d]/g, '') || min));
  field.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') field.blur();
  });

  const stepBy = (dir) => set(current + dir * Math.max(step, bigStep()));
  const bigStep = () => Math.max(step, Math.round((max - min) / 20 / step) * step);

  function setPresets(list) {
    // Equal values (e.g. "100 BB" when that is the minimum) would be duplicates.
    const unique = list.filter((p, i) => list.findIndex((q) => clamp(q.value) === clamp(p.value)) === i);
    render(
      presetRow,
      unique.map((p) =>
        h('button', { type: 'button', class: 'ac-preset', dataset: { value: String(clamp(p.value)) }, onclick: () => set(p.value) }, p.label),
      ),
    );
  }
  setPresets(presets);

  const el = h(
    'div',
    { class: 'amount-control' },
    presetRow,
    h(
      'div',
      { class: 'ac-row' },
      h('button', { type: 'button', class: 'ac-step', 'aria-label': 'Less', onclick: () => stepBy(-1) }, icon('minus')),
      range,
      h('button', { type: 'button', class: 'ac-step', 'aria-label': 'More', onclick: () => stepBy(1) }, icon('plus')),
    ),
    h('div', { class: 'ac-readout' }, field, token),
  );
  paint();
  return {
    el,
    get value() {
      return current;
    },
    set,
    setBounds(nextMin, nextMax, nextPresets) {
      min = nextMin;
      max = nextMax;
      range.min = String(min);
      range.max = String(max);
      if (nextPresets) setPresets(nextPresets);
      set(current, false);
    },
  };
}

/** A decimal token amount field that maps to exact chips (or null). */
export function tokenAmountField({ asset, onChange, placeholder = '0.00' }) {
  const input = h('input', { type: 'text', inputmode: 'decimal', class: 'token-field', placeholder, autocomplete: 'off', 'aria-label': `Amount in ${asset?.symbol ?? 'chips'}` });
  input.addEventListener('input', () => {
    const chips = isOnchain(asset) ? chipsFromToken(input.value, asset) : /^\d+$/.test(input.value.trim()) ? Number(input.value.trim()) : null;
    onChange(chips, input.value);
  });
  return input;
}

// ----- buttons --------------------------------------------------------------------------

/** A two-step button: the first tap arms it, the second within 3 s confirms. */
export function confirmButton({ label, confirmLabel, onConfirm, className = '', iconName }) {
  let timer = null;
  const text = h('span', null, label);
  const button = h('button', { type: 'button', class: `btn ${className}` }, iconName ? icon(iconName) : null, text);
  button.addEventListener('click', () => {
    if (!button.classList.contains('armed')) {
      button.classList.add('armed');
      text.textContent = confirmLabel;
      timer = setTimeout(() => {
        button.classList.remove('armed');
        text.textContent = label;
      }, 3000);
      return;
    }
    clearTimeout(timer);
    button.classList.remove('armed');
    text.textContent = label;
    onConfirm(button);
  });
  return button;
}

/** A copy button that defaults to the standard control size. */
export function copyButton(text, label = 'Copy', className = '') {
  const button = h('button', { type: 'button', class: `btn btn-ghost copy ${className}`.trim(), 'aria-label': label }, icon('copy'), h('span', null, label));
  button.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(typeof text === 'function' ? text() : text);
      button.classList.add('done');
      render(button, icon('check'), h('span', null, 'Copied'));
      setTimeout(() => {
        button.classList.remove('done');
        render(button, icon('copy'), h('span', null, label));
      }, 1600);
    } catch {
      toast('Copy is blocked by the browser. Select the text instead.', { kind: 'error' });
    }
  });
  return button;
}

// ----- skeletons ---------------------------------------------------------------------------

/** One placeholder bone: `sk('line', 'w-60')`, `sk('circle', 'lg')`, `sk('btn')`. */
export function sk(kind = 'line', extra = '') {
  return h('span', { class: `sk sk-${kind} ${extra}`.trim(), 'aria-hidden': 'true' });
}

/** A loading placeholder for screen readers and eyes: bones in a busy region. */
export function skeleton(label, children, className = '') {
  return h('div', { class: `skeleton-panel ${className}`.trim(), role: 'status', 'aria-busy': 'true', 'aria-label': label }, children);
}

/** An avatar or token mark with two lines of text beside it. */
export function skRow(mark = 'circle', widths = ['w-50', 'w-30']) {
  return h('div', { class: 'sk-row' }, sk(mark), h('div', { class: 'sk-stack' }, widths.map((w) => sk('line', w))));
}

export function emptyState({ iconName = 'spark', title, text, action }) {
  return h('div', { class: 'empty' }, h('span', { class: 'empty-icon' }, icon(iconName)), h('strong', null, title), text ? h('p', null, text) : null, action ?? null);
}

/** A circular progress ring (0..1). */
export function ring(fraction, className = '') {
  const r = 15.5;
  const c = 2 * Math.PI * r;
  return s(
    'svg',
    { class: `ring ${className}`, viewBox: '0 0 36 36', 'aria-hidden': 'true' },
    s('circle', { class: 'ring-track', cx: '18', cy: '18', r: String(r) }),
    s('circle', { class: 'ring-fill', cx: '18', cy: '18', r: String(r), 'stroke-dasharray': `${c} ${c}`, 'stroke-dashoffset': String(c * (1 - Math.max(0, Math.min(1, fraction)))) }),
  );
}

/** Calls `tick()` every second until the returned stop function is called. */
export function everySecond(tick) {
  tick();
  const timer = setInterval(tick, 1000);
  return () => clearInterval(timer);
}
