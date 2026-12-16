// The expanded view of a chart: a modal dialog with a large SVG, hover and
// keyboard values, and the same data as an exact table.
import { niceTicks } from '../core/admin.js';
import { h, ltr, render, s } from '../core/dom.js';
import { fmtCompact, fmtInt } from '../core/format.js';
import { t } from '../core/i18n.js';
import { iconButton } from '../ui/button.js';

const W = 640;
const FOCUSABLE = 'button:not([disabled]), [tabindex="0"], a[href], input, select';
const num = (n) => Math.round(n * 100) / 100;
const text = (x, y, anchor, label, extra) => s('text', { x: num(x), y: num(y), 'text-anchor': anchor, ...extra }, label);

/** Returns the SVG with focusable data points plus the hover/focus tooltip. */
function detailChart(spec) {
  const horizontal = spec.kind === 'bars';
  const n = spec.points.length;
  const max = Math.max(1, ...spec.points.map((point) => Number(point.value)));
  const ticks = niceTicks(max);
  const top = ticks.at(-1);
  const m = horizontal ? { l: 150, r: 24, t: 12, b: 30 } : { l: 56, r: 16, t: 14, b: 34 };
  const row = horizontal ? 38 : 0;
  const H = horizontal ? m.t + m.b + n * row : 300;
  const innerW = W - m.l - m.r;
  const innerH = H - m.t - m.b;
  const tip = h('div', { class: 'admin-tip', 'aria-hidden': 'true', hidden: true });
  const wrap = h('div', { class: 'admin-chart-wrap' });

  const along = (v) => (horizontal ? m.l + (v / top) * innerW : m.t + innerH - (v / top) * innerH);
  const grid = ticks.map((tick) => horizontal
    ? [s('line', { class: 'grid', x1: num(along(tick)), x2: num(along(tick)), y1: m.t, y2: H - m.b }),
      text(along(tick), H - m.b + 18, 'middle', fmtCompact(tick))]
    : [s('line', { class: 'grid', x1: m.l, x2: W - m.r, y1: num(along(tick)), y2: num(along(tick)) }),
      text(m.l - 8, along(tick) + 4, 'end', fmtCompact(tick))]);

  const points = spec.points.map((point, i) => {
    const value = Number(point.value);
    const band = (horizontal ? innerH : innerW) / n;
    const pos = (horizontal ? m.t : m.l) + band * i;
    const size = value === 0 ? 0 : Math.max(2, horizontal ? along(value) - m.l : m.t + innerH - along(value));
    const bar = horizontal
      ? s('rect', { class: 'col', x: m.l, y: num(pos + band * 0.2), width: num(size), height: num(band * 0.6), rx: 3 })
      : s('rect', { class: 'col', x: num(pos + band * 0.2), y: num(m.t + innerH - size), width: num(band * 0.6), height: num(size), rx: 3 });
    const label = horizontal
      ? text(m.l - 8, pos + band / 2 + 4, 'end', point.label)
      : text(pos + band / 2, H - m.b + 20, 'middle', point.label);
    // Anchor of the tooltip, as a share of the drawing, so it scales with the SVG.
    const at = horizontal ? [m.l + size, pos + band / 2] : [pos + band / 2, m.t + innerH - size];
    const show = () => {
      for (const other of group.children) other.removeAttribute('data-active');
      node.setAttribute('data-active', '');
      tip.hidden = false;
      tip.style.setProperty('--x', `${(at[0] / W) * 100}%`);
      tip.style.setProperty('--y', `${(at[1] / H) * 100}%`);
      render(tip, h('strong', null, point.label), ltr(fmtInt(point.value)), point.range && h('small', null, point.range));
    };
    const hide = () => { node.removeAttribute('data-active'); tip.hidden = true; };
    const node = s('g', {
      class: 'point', tabindex: 0, role: 'img', 'aria-label': `${point.range ?? point.label}: ${fmtInt(point.value)}`,
      onpointerenter: show, onpointerleave: hide, onfocus: show, onblur: hide,
      onkeydown: (event) => {
        const step = ['ArrowRight', 'ArrowDown'].includes(event.key) ? 1 : ['ArrowLeft', 'ArrowUp'].includes(event.key) ? -1 : 0;
        const next = step && group.children[i + step];
        if (next) { event.preventDefault(); next.focus(); }
      },
    }, s('rect', { class: 'hit', ...(horizontal
      ? { x: 0, y: num(pos), width: W, height: num(band) }
      : { x: num(pos), y: 0, width: num(band), height: H }) }), bar, label);
    return node;
  });
  const group = s('g', { class: 'points' }, points);
  const svg = s('svg', { class: 'admin-svg', viewBox: `0 0 ${W} ${H}`, 'aria-hidden': points.length ? null : 'true', focusable: 'false' },
    s('g', { class: 'axis' }, grid), group);
  render(wrap, h('div', { class: 'admin-chart-inner' }, svg, tip));
  return wrap;
}

function dataTable(spec) {
  const timed = spec.kind === 'columns';
  return h('div', { class: 'admin-table', tabindex: 0, role: 'region', 'aria-label': t('admin.dataTable') },
    h('table', null,
      h('thead', null, h('tr', null, h('th', { scope: 'col' }, t(timed ? 'admin.periodCol' : 'admin.item')),
        h('th', { scope: 'col', class: 'num' }, spec.unit))),
      h('tbody', null, spec.points.map((point) => h('tr', null,
        h('th', { scope: 'row' }, point.range ?? point.label), h('td', { class: 'num' }, ltr(fmtInt(point.value))))))));
}

/** One dialog per dashboard. `open(getSpec, opener)` shows the spec `getSpec()` returns; `refresh()` redraws on new data. */
export function detailDialog() {
  let current = null;
  let opener = null;
  let signature = '';
  const title = h('h2', { id: 'admin-detail-title' });
  const sub = h('p', { class: 'muted' });
  const body = h('div', { class: 'admin-detail-body' });
  const dialog = h('dialog', {
    class: 'admin-detail', 'aria-labelledby': 'admin-detail-title',
    // A click on the backdrop lands on the dialog element itself.
    onclick: (event) => { if (event.target === dialog) dialog.close(); },
    onclose: () => { current = null; opener?.isConnected && opener.focus(); opener = null; },
    onkeydown: (event) => {
      if (event.key !== 'Tab') return;
      const items = [...dialog.querySelectorAll(FOCUSABLE)];
      const edge = event.shiftKey ? items[0] : items.at(-1);
      if (document.activeElement === edge || !dialog.contains(document.activeElement)) {
        event.preventDefault();
        (event.shiftKey ? items.at(-1) : items[0]).focus();
      }
    },
  }, h('header', null, h('div', null, title, sub),
    iconButton({ icon: 'close', label: t('admin.closeDetail'), onclick: () => dialog.close() })), body);

  function draw() {
    const spec = current?.();
    if (!spec) { if (dialog.open) dialog.close(); return; }
    const next = JSON.stringify([spec.title, spec.unit, spec.points.map((p) => [p.label, String(p.value)])]);
    if (next === signature && body.firstChild) return;
    signature = next;
    title.textContent = spec.title;
    sub.textContent = spec.subtitle ?? '';
    render(body, detailChart(spec), dataTable(spec));
  }

  return {
    el: dialog,
    open(getSpec, from) {
      current = getSpec;
      opener = from;
      signature = '';
      draw();
      if (dialog.open) return;
      dialog.showModal();
    },
    refresh: draw,
    close() { if (dialog.open) dialog.close(); },
  };
}
