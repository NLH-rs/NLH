// Building blocks of the operator dashboard: segmented controls, KPI cards
// and compact chart tiles. Each card keeps one DOM structure across loading,
// error and ready states, so a skeleton occupies exactly the final space.
import { chartWidths, sparkPoints } from '../core/admin.js';
import { h, ltr, render, s } from '../core/dom.js';
import { fmtCompact, fmtPercent } from '../core/format.js';
import { t } from '../core/i18n.js';
import { iconButton } from '../ui/button.js';
import { sk } from '../ui/components.js';

/** Compact, readable figure for tight places; the detail view has exact values. */
export const short = (value) => ltr(fmtCompact(Number(value)));

/** A row of toggle buttons. `set(options, current)` keeps focus when only the selection changes. */
export function segmented(label, onpick) {
  const el = h('div', { class: 'admin-segmented', role: 'group', 'aria-label': label });
  let signature = '';
  return {
    el,
    set(options, current) {
      const next = options.map(([value, text]) => `${value}\u0000${text}`).join('\u0001');
      if (next !== signature) {
        signature = next;
        render(el, options.map(([value, text]) => h('button', {
          type: 'button', class: 'admin-seg', dataset: { value }, onclick: () => onpick(value),
        }, text)));
      }
      for (const child of el.children) child.setAttribute('aria-pressed', String(child.dataset.value === String(current)));
      el.hidden = options.length < 2;
    },
  };
}

export function sparkline(values) {
  const width = 120;
  const height = 36;
  const points = sparkPoints(values, width, height, 3);
  const line = points.map(([x, y]) => `${x},${y}`).join(' ');
  const area = `${points[0][0]},${height} ${line} ${points.at(-1)[0]},${height}`;
  return s('svg', { class: 'admin-spark', viewBox: `0 0 ${width} ${height}`, preserveAspectRatio: 'none', 'aria-hidden': 'true', focusable: 'false' },
    s('polygon', { class: 'area', points: area }), s('polyline', { class: 'line', points: line }));
}

const expandButton = (title, onexpand) => iconButton({
  icon: 'external', size: 'sm', label: t('admin.expand', { title }), disabled: true, onclick: (event) => onexpand(event.currentTarget),
});

function failure(message, state) {
  return state === 'error'
    ? h('p', { class: 'msg', role: 'alert', dataset: { kind: 'error' } }, message)
    : h('p', { class: 'msg admin-empty' }, message);
}

function delta(change, good) {
  if (change === undefined) return null;
  if (change === null) return h('span', { class: 'muted' }, t('admin.noBaseline'));
  const trend = change > 0 ? 'up' : change < 0 ? 'down' : 'flat';
  const sign = change > 0 ? '+' : change < 0 ? '-' : '';
  return [
    h('span', { class: 'admin-trend', dataset: { trend, good } }, h('span', { 'aria-hidden': 'true' }, { up: '▲', down: '▼', flat: '▬' }[trend]),
      ' ', ltr(`${sign}${fmtPercent(Math.abs(change))}`)),
    h('span', { class: 'muted' }, t('admin.vsPrevious')),
  ];
}

/**
 * A key figure. `show('pending')`, `show('error', { message })` or
 * `show('ready', { value, change, good, series, foot, note })`.
 */
export function kpiCard({ label, onexpand }) {
  const expand = onexpand && expandButton(label, onexpand);
  const value = h('strong', { class: 'admin-kpi-value' });
  const note = h('div', { class: 'admin-kpi-delta' });
  const slot = h('div', { class: 'admin-kpi-slot' });
  const el = h('article', { class: 'card admin-kpi' }, h('header', null, h('h3', null, label), expand), value, note, slot);
  return {
    el,
    show(state, data = {}) {
      if (expand) expand.disabled = state !== 'ready';
      el.setAttribute('aria-busy', String(state === 'pending'));
      if (state === 'pending') {
        render(value, sk('line', 'xl w-60'));
        render(note, sk('line', 'w-40'));
        render(slot, sk('box'));
      } else if (state !== 'ready') {
        render(value, '—');
        render(note);
        render(slot, failure(data.message, state));
      } else {
        render(value, data.value);
        render(note, data.note ? h('span', { class: 'muted' }, data.note) : delta(data.change, data.good));
        render(slot, data.series ? sparkline(data.series) : data.foot);
      }
    },
  };
}

function compactColumns(spec) {
  const width = 240;
  const height = 80;
  const values = spec.points.map((point) => Number(point.value));
  const max = Math.max(1, ...values);
  const slot = width / values.length;
  return [
    s('svg', { class: 'admin-columns', viewBox: `0 0 ${width} ${height}`, preserveAspectRatio: 'none', 'aria-hidden': 'true', focusable: 'false' },
      s('line', { class: 'base', x1: 0, x2: width, y1: height - 0.5, y2: height - 0.5 }),
      values.map((value, i) => {
        const bar = value === 0 ? 0 : Math.max(2, (value / max) * (height - 4));
        return s('rect', { x: Math.round((i * slot + slot * 0.2) * 100) / 100, y: height - 1 - bar,
          width: Math.round(slot * 0.6 * 100) / 100, height: bar, rx: 2 });
      })),
    h('div', { class: 'admin-axis', 'aria-hidden': 'true' },
      h('span', null, spec.points[0].label), h('span', null, spec.points.at(-1).label)),
  ];
}

function compactBars(spec) {
  const widths = chartWidths(spec.points.map((point) => point.value));
  return h('ul', { class: 'admin-hbars', 'aria-hidden': 'true' }, spec.points.map((point, i) =>
    h('li', null, h('span', { class: 'name' }, point.label),
      h('span', { class: 'admin-bar' }, h('span', { vars: { width: `${widths[i]}%` } })),
      h('b', null, short(point.value)))));
}

/** The text a screen reader gets for a compact chart (the drawing itself is hidden). */
export const chartLabel = (spec) => `${spec.title}: ${spec.points.map((p) => `${p.label} ${p.value}`).join(', ')}`;

/**
 * A compact chart. `show('ready', { spec, summary })` draws it; the expand
 * button opens the detail view for the same spec.
 */
export function chartTile({ title, onexpand }) {
  const expand = expandButton(title, onexpand);
  const body = h('div', { class: 'admin-tile-body' });
  const foot = h('p', { class: 'admin-tile-foot muted' });
  const el = h('article', { class: 'card admin-tile' }, h('header', null, h('h3', null, title), expand), body, foot);
  return {
    el,
    show(state, data = {}) {
      el.setAttribute('aria-busy', String(state === 'pending'));
      expand.disabled = state !== 'ready' || !data.spec.points.some((point) => point.value > 0n);
      if (state === 'pending') {
        render(body, sk('box'));
        render(foot, sk('line', 'w-60'));
      } else if (state !== 'ready') {
        render(body, failure(data.message, state));
        render(foot);
      } else if (!data.spec.points.some((point) => point.value > 0n)) {
        render(body, h('p', { class: 'muted admin-empty' }, t('admin.noChartData')));
        render(foot, data.summary);
      } else {
        render(body, data.spec.kind === 'columns' ? compactColumns(data.spec) : compactBars(data.spec));
        body.setAttribute('role', 'img');
        body.setAttribute('aria-label', chartLabel(data.spec));
        render(foot, data.summary);
        return;
      }
      body.removeAttribute('role');
      body.removeAttribute('aria-label');
    },
  };
}
