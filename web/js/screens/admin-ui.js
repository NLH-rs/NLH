// Building blocks of the operator dashboard: filters, KPI cards and compact
// chart tiles. Each card keeps one DOM structure across loading, error and
// ready states, so a skeleton occupies exactly the final space. A card is one
// big hit target: its open button stretches over the whole card.
import { chartWidths, sparkPoints } from '../core/admin.js';
import { h, ltr, render, s } from '../core/dom.js';
import { fmtPercent } from '../core/format.js';
import { t } from '../core/i18n.js';
import { iconButton } from '../ui/button.js';
import { chips, sk, tokenMark } from '../ui/components.js';
import { chainLogo } from '../ui/chains.js';
import { icon } from '../ui/icons.js';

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

/**
 * The asset filter: the shared filter chips with each asset's coin. Rebuilt
 * only when the options change, so a keyboard user keeps focus on a chip.
 * `set(items, current)` with items `[{ id, label, asset? }]` (no asset: "all").
 */
export function assetFilter(label, onpick) {
  const el = h('div', { class: 'admin-assets' });
  let signature = '';
  let keys = [];
  const pick = (key) => onpick(key);
  return {
    el,
    set(items, value) {
      const next = JSON.stringify(items.map((item) => [item.id, item.label, item.asset?.symbol, item.asset?.chain_id ?? null]));
      if (next !== signature) {
        signature = next;
        render(el, chips({
          label, onChange: pick, value,
          items: items.map((item) => ({
            key: item.id, label: item.label,
            mark: item.asset ? tokenMark(item.asset, '', { badge: false }) : item.all ? chainLogo('all') : null,
          })),
        }));
        keys = items.map((item) => item.id);
      }
      el.querySelectorAll('.chip').forEach((chip, i) => chip.setAttribute('aria-checked', String(keys[i] === value)));
      el.hidden = items.length < 2;
    },
  };
}

export function sparkline(values) {
  const width = 120;
  const height = 40;
  const points = sparkPoints(values, width, height, 3);
  const line = points.map(([x, y]) => `${x},${y}`).join(' ');
  const area = `${points[0][0]},${height} ${line} ${points.at(-1)[0]},${height}`;
  return s('svg', { class: 'admin-spark', viewBox: `0 0 ${width} ${height}`, preserveAspectRatio: 'none', 'aria-hidden': 'true', focusable: 'false' },
    s('polygon', { class: 'area', points: area }), s('polyline', { class: 'line', points: line }));
}

const openButton = (title, onopen) => iconButton({
  icon: 'external', size: 'sm', class: 'admin-open', label: t('admin.expand', { title }), disabled: true, onclick: (event) => onopen(event.currentTarget),
});

function failure(message, state) {
  return state === 'error'
    ? h('p', { class: 'msg', role: 'alert', dataset: { kind: 'error' } }, message)
    : h('p', { class: 'msg admin-empty' }, message);
}

/**
 * The change from the previous period as a chip: an arrow, the percentage and
 * a colour for good or bad. `good` is the direction that is good news ('up',
 * 'down') or 'neutral'. Screen readers get the sentence instead of the glyphs.
 */
export function trendChip(change, good = 'neutral') {
  const percent = fmtPercent(Math.abs(change));
  const trend = Math.abs(change) < 0.00005 ? 'flat' : change > 0 ? 'up' : 'down';
  const spoken = trend === 'flat' ? t('admin.trendFlat') : t(trend === 'up' ? 'admin.trendUp' : 'admin.trendDown', { percent });
  return h('span', { class: 'admin-trend', dataset: { trend, good } },
    trend === 'flat' ? h('span', { class: 'flat', 'aria-hidden': 'true' }, '–') : icon(trend === 'up' ? 'up_arrow' : 'down_arrow'),
    h('span', { 'aria-hidden': 'true' }, ltr(percent)), h('span', { class: 'sr-only' }, spoken));
}

function delta({ change, good, note }) {
  if (note) return h('span', { class: 'muted' }, note);
  if (change === undefined) return null;
  if (change === null) return h('span', { class: 'muted' }, t('admin.noBaseline'));
  return [trendChip(change, good), h('span', { class: 'muted', 'aria-hidden': 'true' }, t('admin.vsPrevious'))];
}

/**
 * A key figure. `show('pending')`, `show('error', { message })` or
 * `show('ready', { value, suffix, change, good, note, sub, series, foot })`:
 * `sub` is the secondary line, `series` a sparkline, `foot` any other node.
 */
export function kpiCard({ label, icon: iconName, onexpand }) {
  const open = onexpand && openButton(label, onexpand);
  const value = h('strong', { class: 'admin-kpi-value' });
  const note = h('div', { class: 'admin-kpi-delta' });
  const sub = h('p', { class: 'admin-kpi-sub muted' });
  const slot = h('div', { class: 'admin-kpi-slot' });
  const el = h('article', { class: 'card admin-kpi' },
    h('header', null, h('span', { class: 'admin-kpi-icon', 'aria-hidden': 'true' }, iconName && icon(iconName)), h('h3', null, label), open),
    value, note, sub, slot);
  return {
    el,
    show(state, data = {}) {
      if (open) open.disabled = state !== 'ready';
      el.setAttribute('aria-busy', String(state === 'pending'));
      if (state === 'pending') {
        render(value, sk('line', 'xl w-60'));
        render(note, sk('line', 'w-40'));
        render(sub, sk('line', 'w-60'));
        render(slot, sk('box'));
      } else if (state !== 'ready') {
        render(value, '—');
        render(note);
        render(sub);
        render(slot, failure(data.message, state));
      } else {
        render(value, data.value, data.suffix ? h('small', null, data.suffix) : null);
        render(note, delta(data));
        render(sub, data.sub ?? null);
        if (data.sub && data.subTip) sub.dataset.tip = data.subTip; else delete sub.dataset.tip;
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
      h('b', null, ltr(spec.unit.compact(point.value))))));
}

/** The text a screen reader gets for a compact chart (the drawing itself is hidden). */
export const chartLabel = (spec) => `${spec.title}: ${spec.points.map((p) => `${p.range ?? p.label} ${spec.unit.exact(p.value)}`).join(', ')}`;

/**
 * A compact chart. `show('ready', { spec, summary })` draws it; the open
 * button (stretched over the tile) opens the detail view for the same spec.
 */
export function chartTile({ title, onexpand }) {
  const open = openButton(title, onexpand);
  const body = h('div', { class: 'admin-tile-body' });
  const foot = h('p', { class: 'admin-tile-foot muted' });
  const el = h('article', { class: 'card admin-tile' }, h('header', null, h('h3', null, title), open), body, foot);
  return {
    el,
    show(state, data = {}) {
      el.setAttribute('aria-busy', String(state === 'pending'));
      open.disabled = state !== 'ready' || !data.spec.points.some((point) => point.value > 0n);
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
