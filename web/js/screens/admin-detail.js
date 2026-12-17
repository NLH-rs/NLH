// The expanded view of a chart: a modal dialog (a full-screen sheet on narrow
// screens) with a header (title, subtitle, summary figure), its own period
// selector, a dependency-free SVG chart and the same data as an exact table.
//
// A chart is described by a spec. `getSpec()` returns the current one on every
// repaint, so the dialog follows new data and shows its own loading, error and
// empty states:
//   { state: 'ready' | 'pending' | 'error' | 'empty', message?, title, subtitle,
//     kind: 'columns' (over time) | 'bars' (categories), unit, points,
//     summary?: { label, value, change?, good?, sub? }, note?,
//     periods?: [[value, label]], period?, onperiod?(value) }
// A point is `{ label, tick?, range?, value: BigInt }`. A unit is `{ name, exact, compact }`.
import { niceTicks } from '../core/admin.js';
import { h, ltr, render, s } from '../core/dom.js';
import { fmtPercent } from '../core/format.js';
import { t } from '../core/i18n.js';
import { iconButton } from '../ui/button.js';
import { sk } from '../ui/components.js';
import { segmented, trendChip } from './admin-ui.js';

const FOCUSABLE = 'button:not([disabled]), [tabindex="0"], a[href], input, select, summary';
const LABEL_SPACE = 84; // pixels one x-axis label needs
const num = (n) => Math.round(n * 100) / 100;
const text = (x, y, anchor, label, extra) => s('text', { x: num(x), y: num(y), 'text-anchor': anchor, ...extra }, label);
const bigOf = (n) => BigInt(Math.round(n));

/** Which points get an x-axis label so that labels never touch. */
export const labelStep = (count, room) => Math.max(1, Math.ceil(count / Math.max(1, Math.floor(room / LABEL_SPACE))));

/** The bucket under a pointer at `x` (drawing units) of a plot that starts at `left`. */
export const bandAt = (x, left, innerWidth, count) => Math.min(count - 1, Math.max(0, Math.floor(((x - left) / innerWidth) * count)));

/** Columns over time: axes with nice ticks, a hover/touch cursor and roving keyboard focus. */
function columnChart(spec, width) {
  const { points, unit } = spec;
  const n = points.length;
  const max = Math.max(1, ...points.map((point) => Number(point.value)));
  const ticks = niceTicks(max);
  const top = ticks.at(-1);
  const tickText = ticks.map((tick) => unit.compact(bigOf(tick)));
  const H = width < 520 ? 240 : 300;
  const m = { l: Math.max(34, 14 + Math.max(...tickText.map((label) => label.length)) * 6.6), r: 14, t: 12, b: 30 };
  const innerW = width - m.l - m.r;
  const innerH = H - m.t - m.b;
  const band = innerW / n;
  const y = (value) => m.t + innerH - (value / top) * innerH;
  const step = labelStep(n, innerW);
  const tip = h('div', { class: 'admin-tip', 'aria-hidden': 'true', hidden: true });
  const wrap = h('div', { class: 'admin-chart-inner' });
  let active = 0;
  let keyboard = false;

  const grid = ticks.map((tick, i) => [
    s('line', { class: tick === 0 ? 'grid base' : 'grid', x1: m.l, x2: width - m.r, y1: num(y(tick)), y2: num(y(tick)) }),
    text(m.l - 8, y(tick) + 4, 'end', tickText[i], { class: 'tick' }),
  ]);
  const labels = points.flatMap((point, i) => (i % step === 0
    ? [text(m.l + band * (i + 0.5), H - m.b + 19, 'middle', point.tick ?? point.label, { class: 'tick' })] : []));
  const cursor = s('line', { class: 'cursor', y1: m.t, y2: m.t + innerH, hidden: '' });

  const nodes = points.map((point, i) => {
    const value = Number(point.value);
    const size = value === 0 ? 0 : Math.max(2, (value / top) * innerH);
    return s('g', { class: 'point', tabindex: i === 0 ? 0 : -1, role: 'img', 'aria-label': `${point.range ?? point.label}: ${unit.exact(point.value)}`,
      onfocus: () => select(i, true), onblur: () => { keyboard = false; hide(); } },
    s('rect', { class: 'hit', x: num(m.l + band * i), y: 0, width: num(band), height: H }),
    s('rect', { class: 'col', x: num(m.l + band * i + band * 0.15), y: num(m.t + innerH - size), width: num(Math.max(1, band * 0.7)), height: num(size), rx: Math.min(3, band * 0.35) }));
  });
  const group = s('g', { class: 'points', onkeydown: (event) => {
    const jump = { ArrowRight: 1, ArrowLeft: -1, PageDown: 7, PageUp: -7 }[event.key];
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? n - 1 : jump === undefined ? null : Math.min(n - 1, Math.max(0, active + jump));
    if (next === null) return;
    event.preventDefault();
    nodes[next].focus();
  } }, nodes);

  function hide() {
    tip.hidden = true;
    cursor.setAttribute('hidden', '');
    for (const node of nodes) node.removeAttribute('data-active');
  }
  function select(i, fromKeyboard = false) {
    const point = points[i];
    keyboard = fromKeyboard;
    nodes[active].setAttribute('tabindex', '-1');
    active = i;
    nodes[i].setAttribute('tabindex', '0');
    for (const [k, node] of nodes.entries()) node.toggleAttribute('data-active', k === i);
    const cx = m.l + band * (i + 0.5);
    cursor.setAttribute('x1', num(cx));
    cursor.setAttribute('x2', num(cx));
    cursor.removeAttribute('hidden');
    tip.hidden = false;
    tip.dataset.edge = cx < width * 0.2 ? 'start' : cx > width * 0.8 ? 'end' : 'middle';
    tip.style.setProperty('--x', `${num((cx / width) * 100)}%`);
    tip.style.setProperty('--y', `${num((y(Number(point.value)) / H) * 100)}%`);
    render(tip, h('small', null, point.range ?? point.label), h('strong', null, ltr(unit.exact(point.value))));
  }
  const pointer = (event) => {
    const box = svg.getBoundingClientRect();
    select(bandAt(((event.clientX - box.left) / box.width) * width, m.l, innerW, n));
  };

  const svg = s('svg', {
    class: 'admin-svg', viewBox: `0 0 ${width} ${H}`, width, height: H, focusable: 'false', role: 'group',
    'aria-roledescription': t('admin.detail.chartRole'), 'aria-label': `${spec.title}. ${t('admin.detail.chartHint')}`,
    onpointermove: pointer, onpointerdown: pointer,
    onpointerleave: (event) => { if (event.pointerType === 'mouse' && !keyboard) hide(); },
  }, s('g', { class: 'axis' }, grid, labels), cursor, group);
  render(wrap, svg, tip);
  return wrap;
}

/** Categories as labelled bars with their exact values: readable at any width, no axis needed. */
function barList(spec) {
  const max = spec.points.reduce((highest, point) => (point.value > highest ? point.value : highest), 0n);
  const total = spec.points.reduce((all, point) => all + point.value, 0n);
  return h('ul', { class: 'admin-bars' }, spec.points.map((point) => {
    const width = max === 0n ? 0 : Number(point.value * 10_000n / max) / 100;
    const share = total === 0n ? null : Number(point.value * 10_000n / total) / 10_000;
    return h('li', null,
      h('span', { class: 'name' }, point.label),
      h('span', { class: 'amount' }, h('b', null, ltr(spec.unit.exact(point.value))), share === null ? null : h('small', { class: 'muted' }, ltr(fmtPercent(share)))),
      h('span', { class: 'admin-bar', 'aria-hidden': 'true' }, h('span', { vars: { width: `${width}%` } })));
  }));
}

function dataTable(spec) {
  const timed = spec.kind === 'columns';
  return h('details', { class: 'admin-data' }, h('summary', null, t('admin.dataTable')),
    h('div', { class: 'admin-table', tabindex: 0, role: 'region', 'aria-label': t('admin.dataTable') },
      h('table', null,
        h('thead', null, h('tr', null, h('th', { scope: 'col' }, t(timed ? 'admin.periodCol' : 'admin.item')),
          h('th', { scope: 'col', class: 'num' }, spec.unit.name))),
        h('tbody', null, spec.points.map((point) => h('tr', null,
          h('th', { scope: 'row' }, point.range ?? point.label), h('td', { class: 'num' }, ltr(spec.unit.exact(point.value)))))))));
}

/** Highest and average interval of a series of columns. */
function stats(spec) {
  if (spec.kind !== 'columns' || !spec.points.length) return null;
  const best = spec.points.reduce((a, b) => (b.value > a.value ? b : a));
  const total = spec.points.reduce((all, point) => all + point.value, 0n);
  return h('dl', { class: 'admin-facts admin-detail-stats' },
    h('div', null, h('dt', null, t('admin.detail.highest')), h('dd', null, ltr(spec.unit.exact(best.value)), h('small', { class: 'muted' }, best.range ?? best.label))),
    h('div', null, h('dt', null, t('admin.detail.average')), h('dd', null, ltr(spec.unit.exact(total / BigInt(spec.points.length))))));
}

/** One dialog per dashboard. `open(getSpec, opener)` shows the spec `getSpec()` returns; `refresh()` redraws on new data. */
export function detailDialog() {
  let current = null;
  let opener = null;
  let signature = '';
  let spec = null;
  let width = 0;
  const title = h('h2', { id: 'admin-detail-title' });
  const sub = h('p', { class: 'admin-detail-sub muted' });
  const figure = h('strong', { class: 'admin-detail-figure' });
  const change = h('span', { class: 'admin-detail-change' });
  const caption = h('span', { class: 'muted' });
  const note = h('p', { class: 'admin-detail-note muted' });
  const summary = h('div', { class: 'admin-detail-summary' }, h('div', null, figure, change), caption, note);
  const periods = segmented(t('admin.period'), (value) => spec?.onperiod?.(value));
  const unitName = h('span', { class: 'admin-detail-unit muted' });
  const controls = h('div', { class: 'admin-detail-controls' }, periods.el, unitName);
  const chart = h('div', { class: 'admin-detail-chart' });
  const body = h('div', { class: 'admin-detail-body' }, chart);
  const extra = h('div', { class: 'admin-detail-extra' });
  const dialog = h('dialog', {
    class: 'admin-detail', 'aria-labelledby': 'admin-detail-title',
    // A click on the backdrop lands on the dialog element itself.
    onclick: (event) => { if (event.target === dialog) dialog.close(); },
    onclose: () => { current = null; opener?.isConnected && opener.focus(); opener = null; observer?.disconnect(); },
    onkeydown: (event) => {
      if (event.key !== 'Tab') return;
      const items = [...dialog.querySelectorAll(FOCUSABLE)].filter((item) => item.tabIndex >= 0 && !item.closest('[hidden]'));
      const edge = event.shiftKey ? items[0] : items.at(-1);
      if (document.activeElement === edge || !dialog.contains(document.activeElement)) {
        event.preventDefault();
        (event.shiftKey ? items.at(-1) : items[0]).focus();
      }
    },
  }, h('header', null, h('div', null, title, sub),
    iconButton({ icon: 'close', label: t('admin.closeDetail'), onclick: () => dialog.close() })),
  summary, controls, body, extra);
  const observer = typeof ResizeObserver === 'function'
    ? new ResizeObserver(() => { if (spec?.state === 'ready' && Math.abs(chart.clientWidth - width) > 8) drawChart(); }) : null;

  function drawChart() {
    width = Math.max(260, Math.round(chart.clientWidth || 640));
    const hasData = spec.points.some((point) => point.value > 0n);
    const drawn = spec.kind === 'columns' ? columnChart(spec, width) : barList(spec);
    render(chart, hasData ? drawn : h('p', { class: 'muted admin-empty' }, t('admin.noChartData')));
    render(extra, hasData ? [stats(spec), dataTable(spec)] : null);
  }

  function placeholder(state, message) {
    if (state === 'pending') {
      render(figure, sk('line', 'xl w-40'));
      render(caption, sk('line', 'w-60'));
      render(chart, sk('box'), h('span', { class: 'sr-only', role: 'status' }, t('admin.detail.loading')));
    } else {
      render(figure, '—');
      render(caption);
      render(chart, state === 'error' ? h('p', { class: 'msg', role: 'alert', dataset: { kind: 'error' } }, message)
        : h('p', { class: 'muted admin-empty' }, message ?? t('admin.noChartData')));
    }
    render(extra);
  }

  function draw() {
    spec = current?.();
    if (!spec) { if (dialog.open) dialog.close(); return; }
    const state = spec.state ?? 'ready';
    const next = JSON.stringify([state, spec.message, spec.title, spec.subtitle, spec.unit?.id, spec.period, spec.summary?.value, spec.note,
      spec.points?.map((p) => [p.label, String(p.value)])]);
    if (next === signature && chart.firstChild) return;
    signature = next;
    title.textContent = spec.title;
    sub.textContent = spec.subtitle ?? '';
    periods.set(spec.periods ?? [], spec.period);
    controls.hidden = !spec.periods && !spec.unit;
    unitName.textContent = spec.unit && spec.kind === 'columns' ? t('admin.detail.unit', { unit: spec.unit.name }) : '';
    body.setAttribute('aria-busy', String(state === 'pending'));
    summary.hidden = state === 'ready' && !spec.summary;
    if (state !== 'ready') { render(change); render(note); note.hidden = true; placeholder(state, spec.message); return; }
    const figureOf = spec.summary ?? {};
    render(figure, figureOf.value === undefined ? null : [ltr(figureOf.value), spec.unit?.suffix ? h('small', null, spec.unit.suffix) : null]);
    render(change, figureOf.change === undefined ? null : figureOf.change === null
      ? h('span', { class: 'muted' }, t('admin.noBaseline'))
      : [trendChip(figureOf.change, figureOf.good), h('span', { class: 'muted', 'aria-hidden': 'true' }, t('admin.vsPrevious'))]);
    render(caption, figureOf.label ?? null);
    render(note, spec.note ?? null);
    note.hidden = !spec.note;
    drawChart();
  }

  return {
    el: dialog,
    open(getSpec, from) {
      current = getSpec;
      opener = from;
      signature = '';
      if (dialog.open) { draw(); return; }
      dialog.showModal();
      draw();
      observer?.observe(chart);
    },
    refresh: draw,
    close() { if (dialog.open) dialog.close(); },
  };
}
