import { fetchBenchmarks } from '../core/api.js';
import { benchmarkQuery, PAGE_SIZE } from '../core/benchmarks.js';
import { h, render } from '../core/dom.js';
import { assetLabel, fmtDateTime, fmtInt, fmtNumber } from '../core/format.js';
import { t } from '../core/i18n.js';
import { go, href } from '../core/router.js';
import { allAssets } from '../core/store.js';
import { button } from '../ui/button.js';
import { avatar, errorText } from '../ui/components.js';
import { infoTip } from '../ui/tooltip.js';

const signed = n => fmtNumber(n, { maximumFractionDigits: 2, signDisplay: 'exceptZero' });

function results({ players, total }, offset, path) {
  if (!total) return h('p', null, t('benchmark.empty'));
  const end = offset + players.length;
  const metric = (label, value) => h('span', { class: 'rank-metric' }, h('small', null, label), value);
  const rows = players.map((p, i) => h('li', null,
    h('a', { class: 'rank-row', href: href('player', p.id) },
      h('span', { class: 'rank-player' }, h('b', null, fmtInt(offset + i + 1)), avatar(p.name, p.id), h('bdi', null, p.name)),
      metric('BB/100', h('strong', { dir: 'ltr' }, signed(p.bb_per_100))),
      metric(t('benchmark.hands'), fmtInt(p.hands)),
      metric(t('benchmark.net'), h('bdi', { dir: 'ltr' }, signed(p.net_bb))),
      metric(t('benchmark.last'), fmtDateTime(p.last_played)))));
  return [
    h('ol', { class: 'rank-list', start: offset + 1 }, rows),
    h('div', { class: 'rank-pages' },
      button({ icon: 'arrow_left', label: t('benchmark.prev'), href: offset ? path(Math.max(0, offset - PAGE_SIZE)) : null, disabled: !offset }),
      h('bdi', null, t('benchmark.range', { start: fmtInt(offset + 1), end: fmtInt(end), total: fmtInt(total) })),
      button({ icon: 'arrow_right', label: t('benchmark.next'), href: end < total ? path(end) : null, disabled: end >= total })),
  ];
}

export function mountBenchmarks(host, { params }) {
  const offset = /^\d+$/.test(params.get('offset')) ? Number(params.get('offset')) : 0;
  const field = (name, label, control, hint) => h('div', { class: 'field' },
    h('div', { class: 'rank-label' }, h('label', { for: `rank-${name}` }, label), hint), control);
  const attrs = name => ({ name, id: `rank-${name}`, class: 'input' });
  function select(name, label, options, hint) {
    const control = h('select', attrs(name), options.map(([value, text]) =>
      h('option', { value, selected: params.get(name) === value }, text)));
    return field(name, label, control, hint);
  }
  const input = (name, label, props) => field(name, label,
    h('input', { ...attrs(name), ...props, value: params.get(name) ?? '' }));
  const form = h('form', { class: 'card rank-filters' },
    select('mode', t('common.player'), [['all', t('benchmark.all')], ['agent', t('benchmark.agent')]],
      infoTip({ label: t('benchmark.agent'), text: t('benchmark.agentInfo') })),
    select('kind', t('benchmark.games'), [['all', t('benchmark.games')], ['cash', t('nav.cash')], ['tournament', t('nav.tournaments')]]),
    select('asset', t('benchmark.assets'), [['', t('benchmark.assets')], ...allAssets().map(a => [a.id, assetLabel(a)])]),
    input('from', t('benchmark.from'), { type: 'date', min: '1970-01-01' }),
    input('to', t('benchmark.to'), { type: 'date', min: '1970-01-01' }),
    input('player', t('benchmark.player'), { type: 'search', dir: 'auto' }),
    input('min_hands', t('benchmark.min'), { type: 'number', min: 1, placeholder: '1' }),
    select('sort', t('benchmark.sort'), [['bb_per_100', 'BB/100'], ['net_bb', t('benchmark.net')],
      ['hands', t('benchmark.hands')], ['last_played', t('benchmark.last')], ['name', t('common.player')]]),
    select('order', h('span', null, h('span', { 'aria-hidden': 'true' }, '↑ / ↓'),
      h('span', { class: 'sr-only' }, `${t('benchmark.asc')} / ${t('benchmark.desc')}`)),
      [['desc', t('benchmark.desc')], ['asc', t('benchmark.asc')]]),
    h('div', { class: 'rank-actions' },
      button({ type: 'submit', label: t('benchmark.apply'), icon: 'filter', variant: 'primary' }),
      button({ label: t('benchmark.reset'), icon: 'refresh', iconOnly: true, onclick: () => {
        if (location.search) go('/benchmarks');
        else form.reset();
      } })));
  const output = h('section', { class: 'card rank-results', 'aria-live': 'polite' });
  render(host, h('div', { class: 'page' },
    h('header', { class: 'benchmark-head' }, h('h1', null, t('benchmark.title')), h('p', null, t('benchmark.intro'))),
    form, form.elements.mode.value === 'agent' && h('p', { class: 'rank-explanation' }, t('benchmark.agentInfo')), output));

  const { from, to } = form.elements;
  function validate() {
    to.setCustomValidity(from.value && to.value && to.value < from.value ? t('benchmark.dates') : '');
    return form.reportValidity();
  }
  form.addEventListener('input', () => to.setCustomValidity(''));
  const path = (filters, start) => {
    const search = new URLSearchParams(filters);
    if (start) search.set('offset', start);
    return `/benchmarks?${search}`;
  };
  const filters = new FormData(form);
  form.addEventListener('submit', event => {
    event.preventDefault();
    if (!validate()) return;
    const next = path(new FormData(form), 0);
    if (next === location.pathname + location.search) load();
    else go(next);
  });
  let active = true;
  async function load() {
    render(output, t('common.loading'));
    try {
      const data = await fetchBenchmarks(benchmarkQuery(filters, offset));
      if (!active) return;
      if (offset && !data.players.length) go(path(filters, 0), { replace: true });
      else render(output, results(data, offset, start => path(filters, start)));
    } catch (error) {
      if (active) render(output, errorText(error), button({ label: t('common.tryAgain'), icon: 'refresh', onclick: load }));
    }
  }
  if (validate()) load();
  return { destroy() { active = false; } };
}
