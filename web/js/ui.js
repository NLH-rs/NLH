// UI kit: icons, avatars, chips, segmented tabs, bottom sheets, a virtual
// list and a searchable picker. Pickers replace <select> everywhere, so a
// choice among thousands of tables or tokens stays fast and usable on a phone.

import { h, render } from './dom.js';

// ----- icons (inline SVG built with DOM APIs, no innerHTML) -------------------

const SVG = 'http://www.w3.org/2000/svg';
const PATHS = {
  search: 'M10.5 3a7.5 7.5 0 0 1 5.9 12.1l4.2 4.2-1.4 1.4-4.2-4.2A7.5 7.5 0 1 1 10.5 3zm0 2a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11z',
  back: 'M15.4 4.6 8 12l7.4 7.4-1.4 1.4L5.2 12 14 3.2z',
  close: 'M6.4 5 12 10.6 17.6 5 19 6.4 13.4 12l5.6 5.6-1.4 1.4-5.6-5.6L6.4 19 5 17.6 10.6 12 5 6.4z',
  menu: 'M4 6h16v2H4zm0 5h16v2H4zm0 5h16v2H4z',
  sun: 'M12 7a5 5 0 1 1 0 10 5 5 0 0 1 0-10zm-1-5h2v3h-2zm0 17h2v3h-2zM2 11h3v2H2zm17 0h3v2h-3zM4.2 5.6l1.4-1.4 2.1 2.1-1.4 1.4zm12.1 12.1 1.4-1.4 2.1 2.1-1.4 1.4zM4.2 18.4l2.1-2.1 1.4 1.4-2.1 2.1zM16.3 6.3l2.1-2.1 1.4 1.4-2.1 2.1z',
  moon: 'M14.5 3A9 9 0 1 0 21 15.5 7.5 7.5 0 0 1 14.5 3z',
  cards: 'M7 3h9a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zm4.5 5c-1.6 1.9-3.5 3-3.5 4.8 0 1.2 1 2 2 2 .5 0 1-.2 1.3-.5-.1 1-.6 1.8-1.1 2.3h2.6c-.5-.5-1-1.3-1.1-2.3.3.3.8.5 1.3.5 1 0 2-.8 2-2C15 11 13.1 9.9 11.5 8z',
  trophy: 'M6 3h12v2h3v3a4 4 0 0 1-4 4h-.4A6 6 0 0 1 13 15.9V18h4v3H7v-3h4v-2.1A6 6 0 0 1 7.4 12H7a4 4 0 0 1-4-4V5h3zm0 4H5v1a2 2 0 0 0 1 1.7zm12 0v2.7A2 2 0 0 0 19 8V7z',
  wallet: 'M4 6a3 3 0 0 1 3-3h11v3h1a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H7a3 3 0 0 1-3-3zm3-1a1 1 0 0 0 0 2h9V5zm10 8a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3z',
  user: 'M12 3a4.5 4.5 0 1 1 0 9 4.5 4.5 0 0 1 0-9zm0 11c4.4 0 8 2.2 8 5v2H4v-2c0-2.8 3.6-5 8-5z',
  chevron: 'm8.6 16.6 4.6-4.6-4.6-4.6L10 6l6 6-6 6z',
  spade: 'M12 2c-4 4.6-8 7-8 11 0 2.8 2.2 4.6 4.6 4.6 1.2 0 2.3-.5 3-1.2-.3 2.3-1.2 4-2.4 5.1h5.6c-1.2-1.1-2.1-2.8-2.4-5.1.7.7 1.8 1.2 3 1.2 2.4 0 4.6-1.8 4.6-4.6 0-4-4-6.4-8-11z',
};

export function icon(name) {
  const svg = document.createElementNS(SVG, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  svg.setAttribute('fill', 'currentColor');
  const path = document.createElementNS(SVG, 'path');
  path.setAttribute('d', PATHS[name]);
  svg.append(path);
  return svg;
}

// ----- identity colours --------------------------------------------------------

export function hue(text) {
  let x = 2166136261;
  for (const ch of String(text)) x = Math.imul(x ^ ch.codePointAt(0), 16777619);
  return (x >>> 0) % 360;
}

// A round badge with the first letters of `label`, coloured from `seed`.
export function avatar(label, seed = label, network = null) {
  const el = h('span', { class: 'avatar', 'aria-hidden': 'true' }, String(label).replace(/[^\p{L}\p{N}]/gu, '').slice(0, 4).toUpperCase() || '?');
  el.style.setProperty('--hue', hue(seed));
  if (network) {
    const dot = h('span', { class: 'net' });
    dot.style.setProperty('--net-hue', hue(network));
    el.append(dot);
  }
  return el;
}

// ----- chips and segmented tabs -----------------------------------------------

// Toggle chips: `items` [{ key, label }]; one is pressed. Returns the element.
export function chipGroup(items, selected, onPick, label) {
  const group = h('div', { class: 'chips', role: 'group', 'aria-label': label });
  for (const item of items) {
    group.append(
      h('button', { type: 'button', class: 'chip', 'aria-pressed': String(item.key === selected), onclick: () => onPick(item.key) }, item.label),
    );
  }
  return group;
}

export function segmented(items, selected, onPick, label) {
  const group = h('div', { class: 'segmented', role: 'tablist', 'aria-label': label });
  for (const item of items) {
    group.append(
      h('button', { type: 'button', role: 'tab', 'aria-selected': String(item.key === selected), onclick: () => onPick(item.key) }, item.label),
    );
  }
  return group;
}

export function searchBox(placeholder, onInput, value = '') {
  const input = h('input', { type: 'search', placeholder, value, 'aria-label': placeholder, autocomplete: 'off', enterkeyhint: 'search' });
  input.addEventListener('input', () => onInput(input.value.trim().toLowerCase()));
  return h('div', { class: 'search' }, icon('search'), input);
}

// ----- sheets -------------------------------------------------------------------

// A modal bottom sheet (centred dialog on wide screens). `build(close)`
// returns { body, foot? }. Resolves with whatever `close(value)` passes.
export function sheet(title, build, { flush = false, tall = false } = {}) {
  return new Promise((resolve) => {
    const dialog = h('dialog', { class: `sheet${tall ? ' tall' : ''}`, 'aria-label': title });
    let result;
    const close = (value) => {
      result = value;
      dialog.close();
    };
    const { body, foot } = build(close);
    dialog.append(
      h('div', { class: 'sheet-head' }, h('h2', null, title), h('button', { type: 'button', class: 'icon', 'aria-label': 'Close', onclick: () => close(undefined) }, icon('close'))),
      h('div', { class: `sheet-body${flush ? ' flush' : ''}` }, body),
    );
    if (foot) dialog.append(h('div', { class: 'sheet-foot' }, foot));
    dialog.addEventListener('click', (event) => {
      if (event.target === dialog) close(undefined);
    });
    dialog.addEventListener('close', () => {
      dialog.remove();
      resolve(result);
    });
    document.body.append(dialog);
    dialog.showModal();
  });
}

export function confirmSheet(title, text, confirmLabel, kind = '') {
  return sheet(title, (close) => ({
    body: h('p', null, text),
    foot: [
      h('button', { type: 'button', class: 'ghost', onclick: () => close(false) }, 'Cancel'),
      h('button', { type: 'button', class: kind, onclick: () => close(true) }, confirmLabel),
    ],
  }));
}

// ----- virtual list ---------------------------------------------------------------

// Renders only the visible rows of `items` (fixed `rowHeight`), so lists of
// tens of thousands of entries stay smooth. `renderRow(item)` builds a row.
export class VirtualList {
  constructor({ rowHeight, renderRow, empty = 'Nothing here.' }) {
    this.rowHeight = rowHeight;
    this.renderRow = renderRow;
    this.emptyText = empty;
    this.items = [];
    this.inner = h('div', { class: 'vlist-inner' });
    this.el = h('div', { class: 'vlist', role: 'list' }, this.inner);
    this.el.addEventListener('scroll', () => this.#draw(), { passive: true });
    this.observer = new ResizeObserver(() => this.#draw());
    this.observer.observe(this.el);
    this.key = '';
  }

  set(items, key = null) {
    this.items = items;
    this.key = key ?? '';
    this.inner.style.height = `${items.length * this.rowHeight}px`;
    this.drawn = null;
    this.#draw();
  }

  destroy() {
    this.observer.disconnect();
  }

  #draw() {
    if (this.items.length === 0) {
      render(this.inner, h('p', { class: 'empty' }, this.emptyText));
      this.inner.style.height = 'auto';
      return;
    }
    const height = this.el.clientHeight || 400;
    const first = Math.max(0, Math.floor(this.el.scrollTop / this.rowHeight) - 4);
    const last = Math.min(this.items.length, Math.ceil((this.el.scrollTop + height) / this.rowHeight) + 4);
    const range = `${first}:${last}`;
    if (this.drawn === range) return;
    this.drawn = range;
    const rows = [];
    for (let i = first; i < last; i += 1) {
      const row = h('div', { class: 'vrow', role: 'listitem' }, this.renderRow(this.items[i], i));
      row.style.top = `${i * this.rowHeight}px`;
      row.style.height = `${this.rowHeight}px`;
      rows.push(row);
    }
    render(this.inner, rows);
  }
}

// A searchable list in a sheet. `items` [{ key, title, sub?, side?, lead?, search }].
// Resolves with the picked key, or undefined when dismissed.
export function pick(title, items, { selected = null, placeholder = 'Search' } = {}) {
  return sheet(
    title,
    (close) => {
      const list = new VirtualList({
        rowHeight: 60,
        empty: 'No matches.',
        renderRow: (item) =>
          h(
            'button',
            { type: 'button', class: 'list-row', 'aria-current': item.key === selected ? 'true' : null, onclick: () => close(item.key) },
            item.lead ?? null,
            h('span', { class: 'main' }, h('span', { class: 'title' }, item.title), item.sub ? h('span', { class: 'sub' }, item.sub) : null),
            item.side ? h('span', { class: 'side' }, item.side) : null,
          ),
      });
      const filter = (query) => list.set(query ? items.filter((i) => i.search.includes(query)) : items);
      queueMicrotask(() => filter(''));
      return { body: [searchBox(placeholder, filter), list.el] };
    },
    { flush: true, tall: true },
  );
}

// An amount chooser: slider, stepper, presets. Resolves with a number.
export function amountSheet({ title, min, max, initial, step = 1, presets = [], describe, confirm }) {
  return sheet(title, (close) => {
    const clamp = (n) => Math.min(max, Math.max(min, Math.round(Number(n) / step) * step || min));
    let value = clamp(initial ?? min);
    const big = h('p', { class: 'amount-big' });
    const detail = h('p', { class: 'muted', 'aria-live': 'polite' });
    const range = h('input', { type: 'range', min, max, step, value, 'aria-label': title });
    const number = h('input', { type: 'number', min, max, step, value, inputmode: 'numeric', 'aria-label': `${title}, exact` });
    const ok = h('button', { type: 'button', onclick: () => close(value) });
    const set = (n, from) => {
      value = clamp(n);
      if (from !== range) range.value = value;
      if (from !== number) number.value = value;
      const text = describe(value);
      big.textContent = text.big;
      detail.textContent = text.detail ?? '';
      ok.textContent = confirm(value);
    };
    range.addEventListener('input', () => set(range.value, range));
    number.addEventListener('change', () => set(number.value, null));
    const nudge = (d) => set(value + d * Math.max(step, Math.round((max - min) / 20)));
    set(value);
    return {
      body: [
        big,
        detail,
        range,
        h('div', { class: 'stepper' }, h('button', { type: 'button', class: 'ghost', 'aria-label': 'Less', onclick: () => nudge(-1) }, '−'), number, h('button', { type: 'button', class: 'ghost', 'aria-label': 'More', onclick: () => nudge(1) }, '+')),
        presets.length ? h('div', { class: 'chips' }, presets.map((p) => h('button', { type: 'button', class: 'chip', onclick: () => set(p.value) }, p.label))) : null,
      ],
      foot: [h('button', { type: 'button', class: 'ghost', onclick: () => close(undefined) }, 'Cancel'), ok],
    };
  });
}
