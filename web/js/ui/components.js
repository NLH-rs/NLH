// Reusable controls. None of them is a modal or a <select>: choices among
// many items (tokens, networks) are inline chips or a searchable combobox
// over a virtual list, so 1,000 tokens render only the rows in view.

import { h, s, render, vars } from '../core/dom.js';
import { assetLabel, assetSearchText, chipsFromToken, compareText, fmtInt, hue, isOnchain, networkLabel, networkOf, tokenAmount } from '../core/format.js';
import { hasMessage, t } from '../core/i18n.js';
import { button, iconButton, setButton } from './button.js';
import { assetChainLogo, chainLogo } from './chains.js';
import { icon } from './icons.js';
import { infoTip } from './tooltip.js';

// ----- toasts --------------------------------------------------------------------

// The messages are short enough for one line: a field's message slot (see
// `messageSlot`) never grows. An error's `code` names its text, `error.<code>`
// in the locale files; a code without one shows the server's own message.
/** A readable, translated message for an error (an ApiError or any thrown value). */
export function errorText(error) {
  if (!error) return t('error.fallback');
  const key = `error.${error.code}`;
  return (error.code && hasMessage(key) ? t(key) : error.message) ?? String(error);
}

let toastRegion = null;

export function toast(message, { kind = 'info', timeout = kind === 'error' ? 6000 : 3500 } = {}) {
  toastRegion ??= document.getElementById('toasts');
  const el = h(
    'div',
    { class: `toast toast-${kind}`, role: kind === 'error' ? 'alert' : 'status' },
    icon(kind === 'error' ? 'warning' : kind === 'success' ? 'check' : 'info'),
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

// ----- messages without layout shift ---------------------------------------------------

let slotCount = 0;

/**
 * The one pattern for a message about a field or a form: a slot of fixed
 * height under it that swaps between a hint and a problem, so showing or
 * hiding a message never moves anything. One line (a longer message is cut
 * with an ellipsis and carries its full text as a tooltip), a live region so
 * screen readers hear it. Messages that belong to no field (a network error,
 * "saved") go to `toast` instead, which floats above the page.
 *
 *   const msg = messageSlot({ hint: 'At most 32 characters' });
 *   input.setAttribute('aria-describedby', msg.el.id);
 *   msg.error('That name is taken.');   // red; `msg.ok(text)` is green
 *   msg.clear();                        // back to the hint
 *
 * Give the slot a `hint` only when it earns its line; an empty slot still
 * keeps its height, so the form does not change when a problem appears.
 */
export function messageSlot({ hint = '', id = `msg-${(slotCount += 1)}` } = {}) {
  const el = h('p', { class: 'msg', id, role: 'status' });
  const set = (kind, text) => {
    el.dataset.kind = text ? kind : 'hint';
    el.setAttribute('aria-live', kind === 'error' && text ? 'assertive' : 'polite');
    el.textContent = text || hint;
    // A message cut by the line's width keeps its full text for hover and focus.
    delete el.dataset.tip;
    if (el.textContent) requestAnimationFrame(() => el.scrollWidth > el.clientWidth && (el.dataset.tip = el.textContent));
  };
  set('hint', '');
  return {
    el,
    error: (text) => set('error', text),
    ok: (text) => set('ok', text),
    hint: (text) => set('hint', text),
    clear: () => set('hint', ''),
    get text() {
      return el.dataset.kind === 'hint' ? '' : el.textContent;
    },
  };
}

/**
 * A labelled form field with its message slot: label (with an optional info
 * tooltip), the control, and the slot, wired together for assistive tech.
 * Returns `{ el, control, msg }`.
 */
export function field({ label, control, hint = '', info = null, className = '' }) {
  const msg = messageSlot({ hint });
  control.id ||= `fld-${(slotCount += 1)}`;
  control.setAttribute('aria-describedby', msg.el.id);
  const el = h(
    'div',
    { class: `field ${className}`.trim() },
    label ? h('label', { for: control.id }, label, info ? infoTip({ text: info, label: t('common.about', { topic: label }) }) : null) : null,
    control,
    msg.el,
  );
  return { el, control, msg };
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

// A token and its settlement network are distinct (ETH on Base, for
// example). Keep the chain badge separate even when the symbols coincide.
const TOKEN_ICONS = new Map([['ETH', 1], ['POL', 137], ['BNB', 56]]);
function tokenFace(symbol, play) {
  if (play) return chainLogo(null, { className: 'coin-face' });
  const chain = TOKEN_ICONS.get(symbol);
  if (chain) return chainLogo(chain, { className: 'coin-face' });
  if (symbol === 'USDC' || symbol === 'USDT') {
    return s('svg', { class: 'coin-face', viewBox: '0 0 32 32', 'aria-hidden': 'true' },
      s('circle', { cx: 16, cy: 16, r: 14, fill: symbol === 'USDC' ? '#2269bc' : '#008667' }),
      symbol === 'USDC'
        ? s('path', { fill: 'none', stroke: 'white', 'stroke-width': 1.85, 'stroke-linecap': 'round',
          d: 'M20 12.5c-1-4.2-8-3.7-8 .4 0 4.3 8 1.8 8 6.2 0 4.1-7.5 4.8-8.4.2M16 8v2m0 12v2M12 6.4a10.4 10.4 0 0 0 0 19.2M20 6.4a10.4 10.4 0 0 1 0 19.2' })
        : s('path', { fill: 'white', 'fill-rule': 'evenodd',
          d: 'M8.5 8h15v3.7H18v4.7h-4v-4.7H8.5ZM14 18h4v7h-4ZM5 16q0-2.4 11-2.4T27 16t-11 2.5T5 16m1.6-.3q0 1.4 9.4 1.4t9.4-1.4-9.4-1.6-9.4 1.6' }));
  }
  return h('span', { class: 'tm-symbol' }, symbol.slice(0, 3));
}

export function tokenMark(asset, className = '') {
  const symbol = asset?.symbol ?? '?';
  return h(
    'span',
    { class: `token-mark ${className}`, 'aria-hidden': 'true', vars: { hue: hue(symbol) } },
    document.documentElement.hasAttribute('data-club')
      ? tokenFace(symbol.toUpperCase(), asset?.kind === 'play')
      : h('span', { class: 'tm-symbol' }, symbol.slice(0, symbol.length > 4 ? 3 : 4)),
    isOnchain(asset) || asset?.chain ? assetChainLogo(asset, { className: 'tm-chain' }) : null,
  );
}

// ----- chips, segments, search -------------------------------------------------------

/**
 * A row of filter chips that scrolls sideways. `items`: [{ key, label, count?,
 * icon?, chain? }]: `icon` is a line icon, `chain` a network logo (chain id,
 * 'all' or null for play money). Calls `onChange(key)`; the caller re-renders
 * with the new value. `className`: `chips-seg` makes the options one track;
 * `chips-compact` shows only the logo or icon of every chip but the chosen
 * one, and `chips-icons` only the logo or icon of all, on narrow screens
 * (the label is then each chip's tooltip and accessible name).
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
          // The label is a tooltip where a compact strip hides it (see `.chips-compact`).
          'data-tip': item.label,
          'data-tip-when': 'collapsed',
          'aria-checked': String(item.key === value),
          onclick: () => item.key !== value && onChange(item.key),
        },
        item.chain !== undefined ? chainLogo(item.chain) : item.icon ? icon(item.icon) : null,
        h('span', { class: 'chip-label' }, item.label),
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

let searchCount = 0;

/**
 * A search that takes the room of one icon button until it is wanted: the
 * button reveals the field and focuses it; the field folds back when it loses
 * focus empty, and Escape clears and closes it (focus returns to the button).
 * A field with text stays open. Returns `{ el, input, open(), close() }`; the
 * parent should let `el` grow (`.xsearch.is-open` is `flex: 1`).
 */
export function expandableSearch({ placeholder, value = '', onInput, label = placeholder, className = '' }) {
  const id = `xs-${(searchCount += 1)}`;
  const field = searchField({ placeholder, value, onInput, label, className: 'xs-field' });
  const input = field.querySelector('input');
  input.id = id;
  const toggle = iconButton({ icon: 'search', label, variant: 'secondary', 'aria-expanded': 'false', 'aria-controls': id, onclick: () => open() });
  const el = h('div', { class: `xsearch ${className}`.trim() }, toggle, field);

  function set(next) {
    el.classList.toggle('is-open', next);
    toggle.hidden = next;
    toggle.setAttribute('aria-expanded', String(next));
    field.toggleAttribute('inert', !next);
  }
  function open() {
    set(true);
    input.focus({ preventScroll: true });
  }
  function close({ refocus = false } = {}) {
    set(false);
    if (refocus) toggle.focus({ preventScroll: true });
  }
  input.addEventListener('blur', () => !input.value && close());
  input.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape') return;
    event.preventDefault();
    event.stopPropagation();
    if (input.value) {
      input.value = '';
      onInput('');
    }
    close({ refocus: true });
  });
  set(Boolean(value));
  return { el, input, open, close };
}

let switchCount = 0;

/** Keep the info button outside both labels so clicks activate the switch. */
export function toggle({ label, checked, onChange, hint }) {
  const id = `switch-${++switchCount}`;
  const input = h('input', { id, type: 'checkbox', role: 'switch', checked });
  input.addEventListener('change', () => onChange(input.checked));
  return h(
    'div',
    { class: 'toggle' },
    h('span', { class: 'toggle-text' }, h('label', { for: id }, label), hint ? infoTip({ text: hint, label: t('common.about', { topic: label }) }) : null),
    input,
    h('label', { for: id, class: 'toggle-track', 'aria-hidden': 'true' }, h('span', { class: 'toggle-thumb' })),
  );
}

// ----- virtual list ------------------------------------------------------------------

/**
 * Renders only the rows in view (plus a margin). Rows have a fixed height in
 * CSS pixels; `renderRow(item, index)` returns an element.
 *
 * By default the list is its own scroller (a popup list, a fixed-height box).
 * With `page: true` it has no scrollbar of its own: it is as tall as all its
 * rows and follows the scroll of the page (`.screen`), painting only the rows
 * in view, so a long list never traps the wheel or the touch in an inner
 * scroll area.
 */
export class VirtualList {
  #items = [];
  #first = -1;
  #last = -1;
  #scroller = null;

  constructor({ rowHeight, renderRow, className = '', label, empty = null, role = 'list', page = false }) {
    this.rowHeight = rowHeight;
    this.renderRow = renderRow;
    this.empty = empty;
    this.page = page;
    this.spacer = h('div', { class: 'vl-spacer' });
    this.window = h('div', { class: 'vl-window', role });
    this.el = h('div', { class: `vlist${page ? ' vlist-page' : ''} ${className}`.trim(), 'aria-label': label }, this.spacer, this.window);
    this.el.addEventListener('scroll', () => this.#paint(), { passive: true });
    new ResizeObserver(() => {
      if (page) this.#follow();
      this.#paint(true);
    }).observe(this.el);
  }

  /** Starts following the page's scroll once the list is in it. */
  #follow() {
    const scroller = this.el.closest('.screen');
    if (!scroller || scroller === this.#scroller) return;
    this.#scroller?.removeEventListener('scroll', this.#onScroll);
    this.#scroller = scroller;
    scroller.addEventListener('scroll', this.#onScroll, { passive: true });
  }

  #onScroll = () => this.#paint();

  /** The visible span in the list's own coordinates: [top, bottom). */
  #viewport() {
    if (!this.page) return [this.el.scrollTop, this.el.scrollTop + (this.el.clientHeight || 400)];
    const scroller = this.#scroller;
    if (!scroller) return [0, 400];
    const top = scroller.getBoundingClientRect().top - this.el.getBoundingClientRect().top;
    return [top, top + scroller.clientHeight];
  }

  setItems(items) {
    this.#items = items;
    this.spacer.style.setProperty('height', `${items.length * this.rowHeight}px`);
    if (!this.page && this.el.scrollTop > items.length * this.rowHeight) this.el.scrollTop = 0;
    this.#paint(true);
  }

  get items() {
    return this.#items;
  }

  scrollToIndex(index) {
    if (this.page) {
      this.el.scrollIntoView({ block: 'nearest' });
      return;
    }
    const top = index * this.rowHeight;
    const bottom = top + this.rowHeight;
    if (top < this.el.scrollTop) this.el.scrollTop = top;
    else if (bottom > this.el.scrollTop + this.el.clientHeight) this.el.scrollTop = bottom - this.el.clientHeight;
    this.#paint(true);
  }

  #paint(force = false) {
    if (this.page && !this.#scroller) this.#follow();
    // Nothing to list: the box takes its height from the message, not from the (absent) rows.
    this.el.classList.toggle('is-empty', this.#items.length === 0);
    const [from, to] = this.#viewport();
    const overscan = 6;
    const first = Math.min(this.#items.length, Math.max(0, Math.floor(from / this.rowHeight) - overscan));
    const last = Math.min(this.#items.length, Math.max(first, Math.ceil(to / this.rowHeight) + overscan));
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

  destroy() {
    this.#scroller?.removeEventListener('scroll', this.#onScroll);
    this.#scroller = null;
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
const networkChip = (asset) => h('span', { class: 'net-chip' }, assetChainLogo(asset), networkLabel(asset));

/** The token's balance as a person reads it: token units, with chips below. */
function balanceText(asset, chipsHeld) {
  return isOnchain(asset) ? [tokenAmount(chipsHeld, asset), t('amount.chips', { count: chipsHeld })] : [fmtInt(chipsHeld), t('amount.playChips')];
}

/**
 * An inline, searchable asset chooser: an ARIA combobox (typing filters,
 * arrows move, Enter picks, Escape closes) over a virtual listbox. Each
 * option shows the token, its network and the balance. The list is sized to
 * fit the space left in the viewport above the dock, opening upwards when
 * there is more room there, and closes on an outside tap.
 * `balanceOf(id)` orders and annotates the candidate `assets`.
 */
export function assetCombobox({ assets, value, onPick, balanceOf = () => 0, label = t('combo.label'), placeholder = t('combo.placeholder') }) {
  const id = `cb-${Math.random().toString(36).slice(2, 8)}`;
  let query = '';
  let active = 0;
  let open = false;
  const ordered = () =>
    assets
      .filter((a) => !query || assetSearchText(a).includes(query))
      .sort((a, b) => (balanceOf(b.id) > 0) - (balanceOf(a.id) > 0) || compareText(a.symbol, b.symbol) || compareText(networkOf(a), networkOf(b)));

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
    empty: () => h('div', { class: 'cb-empty' }, t('combo.empty')),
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
        : h('span', { class: 'muted' }, t('combo.choose')),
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
export function amountControl({ min, max, value, step = 1, asset = null, presets = [], label = t('amount.label'), onChange = () => {} }) {
  let current = clamp(value ?? min);
  const range = h('input', { type: 'range', class: 'ac-range', min: String(min), max: String(max), step: String(step), value: String(current), 'aria-label': label });
  const field = h('input', { type: 'text', inputmode: 'numeric', class: 'ac-field', 'aria-label': t('amount.inChips', { label }), value: String(current), autocomplete: 'off' });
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
    token.textContent = isOnchain(asset) ? t('amount.about', { token: tokenAmount(current, asset), symbol: asset.symbol }) : t('amount.chips', { count: current });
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
        button({ label: p.label, variant: 'secondary', size: 'sm', class: 'ac-preset', dataset: { value: String(clamp(p.value)) }, onclick: () => set(p.value) }),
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
      iconButton({ icon: 'minus', label: t('amount.less'), variant: 'secondary', size: 'sm', class: 'ac-step', onclick: () => stepBy(-1) }),
      range,
      iconButton({ icon: 'plus', label: t('amount.more'), variant: 'secondary', size: 'sm', class: 'ac-step', onclick: () => stepBy(1) }),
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
  const input = h('input', { type: 'text', inputmode: 'decimal', class: 'token-field', placeholder, autocomplete: 'off', 'aria-label': asset?.symbol ? t('amount.inToken', { symbol: asset.symbol }) : t('amount.inChipsShort') });
  input.addEventListener('input', () => {
    const chips = isOnchain(asset) ? chipsFromToken(input.value, asset) : /^\d+$/.test(input.value.trim()) ? Number(input.value.trim()) : null;
    onChange(chips, input.value);
  });
  return input;
}

// ----- buttons --------------------------------------------------------------------------

/**
 * A two-step button: the first press arms it (it shows `confirmLabel`, in the
 * danger colour), the second within 3 s confirms. Takes `button()`'s options
 * (`variant`, `size`, `collapse`, ...); an armed button always shows its words.
 */
export function confirmButton({ label, confirmLabel, onConfirm, icon: iconName, ...options }) {
  let timer = null;
  const el = button({ ...options, label, icon: iconName, onclick: () => press() });
  const disarm = () => {
    clearTimeout(timer);
    el.classList.remove('armed');
    setButton(el, { label });
  };
  function press() {
    if (!el.classList.contains('armed')) {
      el.classList.add('armed');
      setButton(el, { label: confirmLabel });
      timer = setTimeout(disarm, 3000);
      return;
    }
    disarm();
    onConfirm(el);
  }
  return el;
}

/** A copy button: copies `text` (or what a function returns) and shows a check for a moment. */
export function copyButton(text, label = t('common.copy'), options = {}) {
  const el = button({ variant: 'ghost', ...options, label, icon: 'copy', class: `copy ${options.class ?? ''}`.trim() });
  el.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(typeof text === 'function' ? text() : text);
      el.classList.add('done');
      setButton(el, { icon: 'check', label: t('common.copied') });
      setTimeout(() => {
        el.classList.remove('done');
        setButton(el, { icon: 'copy', label });
      }, 1600);
    } catch {
      toast(t('common.copyBlocked'), { kind: 'error' });
    }
  });
  return el;
}

// ----- status and headings -------------------------------------------------------------

const PHASE_ICONS = { registering: 'user_plus', running: 'play', finished: 'trophy', cancelled: 'close' };

/** A tournament phase as a small pill with its icon: the same everywhere it appears. */
export function phasePill(phase) {
  const key = `phase.${phase}`;
  const label = hasMessage(key) ? t(key) : phase;
  return h('span', { class: `pill pill-${phase}`, 'data-tip': label, 'data-tip-when': 'collapsed' }, icon(PHASE_ICONS[phase] ?? 'info'), h('span', { class: 'pill-label' }, label));
}

/** The heading of a card: icon, title and, optionally, an info tip in place of a sentence. */
export function cardTitle(iconName, title, info = null) {
  return h('h2', null, icon(iconName), h('span', null, title), info ? infoTip({ text: info, label: t('common.about', { topic: title }) }) : null);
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

export function stageSkeleton(label) {
  return h('div', { class: 'stage-skeleton', role: 'status', 'aria-label': label, 'aria-busy': 'true' },
    sk('circle', 'sk-felt'),
    document.documentElement.hasAttribute('data-club') ?
      Array.from({ length: 6 }, () => h('div', { class: 'sk-seat' }, sk('line', 'w-80'), sk('line', 'w-50'))) : null,
    h('div', { class: 'sk-board' }, Array.from({ length: 5 }, () => sk('box'))));
}

/** An avatar or token mark with two lines of text beside it. */
export function skRow(mark = 'circle', widths = ['w-50', 'w-30']) {
  return h('div', { class: 'sk-row' }, sk(mark), h('div', { class: 'sk-stack' }, widths.map((w) => sk('line', w))));
}

/** A centred message for an empty list or a missing page: icon, title, optional line and action. */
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
