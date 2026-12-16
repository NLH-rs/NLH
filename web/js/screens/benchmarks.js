import { fetchBenchmarks } from '../core/api.js';
import { benchmarkPath, benchmarkQuery, PAGE_SIZE, readFilters } from '../core/benchmarks.js';
import { h, render } from '../core/dom.js';
import { assetLabel, fmtDateTime, fmtInt, fmtNumber } from '../core/format.js';
import { t } from '../core/i18n.js';
import { go, href } from '../core/router.js';
import { allAssets } from '../core/store.js';
import { hasPlay } from '../core/mode.js';
import { roomTagline } from '../ui/brand.js';
import { button } from '../ui/button.js';
import { avatar, chips, emptyState, errorText, sk, toggle } from '../ui/components.js';
import { infoTip } from '../ui/tooltip.js';

const signed = n => fmtNumber(n, { maximumFractionDigits: 2, signDisplay: 'exceptZero' });
const reducedMotion = () => matchMedia('(prefers-reduced-motion: reduce)').matches;

// One row, loaded or not. The placeholder uses the same markup and classes, so
// the page keeps its shape when the players arrive.
function rankRow(rank, p) {
  const metric = (label, value) => h('span', { class: 'rank-metric' }, h('small', null, label), value);
  const bone = (width = '') => sk('line', `rank-bone ${width}`);
  const body = [
    h('span', { class: 'rank-player' }, h('b', null, fmtInt(rank)), p ? avatar(p.name, p.id) : sk('circle', 'rank-avatar'),
      p ? h('bdi', null, p.name) : bone('w-60')),
    metric('BB/100', p ? h('strong', { dir: 'ltr' }, signed(p.bb_per_100)) : bone('w-50')),
    metric(t('benchmark.hands'), p ? h('span', null, fmtInt(p.hands)) : bone('w-50')),
    metric(t('benchmark.net'), p ? h('bdi', { dir: 'ltr' }, signed(p.net_bb)) : bone('w-50')),
    metric(t('benchmark.last'), p ? h('span', null, fmtDateTime(p.last_played)) : bone('w-80')),
  ];
  return h('li', null, p ? h('a', { class: 'rank-row', href: href('player', p.id) }, body) : h('div', { class: 'rank-row', 'aria-hidden': 'true' }, body));
}

function pager(offset, total, path, count) {
  const end = offset + count;
  return h('div', { class: 'rank-pages' },
    button({ icon: 'arrow_left', label: t('benchmark.prev'), href: total && offset ? path(Math.max(0, offset - PAGE_SIZE)) : null, disabled: !total || !offset }),
    total ? h('bdi', null, t('benchmark.range', { start: fmtInt(offset + 1), end: fmtInt(end), total: fmtInt(total) })) : sk('line', 'rank-range'),
    button({ icon: 'arrow_right', label: t('benchmark.next'), href: total && end < total ? path(end) : null, disabled: !total || end >= total }));
}

function placeholder(offset) {
  return h('div', { class: 'rank-sheet is-loading', role: 'status', 'aria-busy': 'true', 'aria-label': t('benchmark.loading') },
    h('ol', { class: 'rank-list', start: offset + 1 }, Array.from({ length: PAGE_SIZE }, (_, i) => rankRow(offset + i + 1, null))),
    pager(offset, 0, null, 0));
}

function results({ players, total }, offset, path) {
  if (!total) return h('div', { class: 'rank-sheet' }, emptyState({ iconName: 'trophy', title: t('benchmark.empty') }));
  return h('div', { class: 'rank-sheet' },
    h('ol', { class: 'rank-list', start: offset + 1 }, players.map((p, i) => rankRow(offset + i + 1, p))),
    pager(offset, total, path, players.length));
}

export function mountBenchmarks(host, { params }) {
  const offset = /^\d+$/.test(params.get('offset')) ? Number(params.get('offset')) : 0;
  const filters = readFilters(params);
  const path = start => benchmarkPath(filters, start);
  const open = next => {
    if (next === location.pathname + location.search) load();
    else go(next);
  };
  // A chip applies at once and keeps whatever else is typed in the form.
  const choose = patch => open(benchmarkPath({ ...filters, ...typed(), ...patch }, 0));

  const group = (name, label, items, hint) => h('div', { class: 'rank-group' },
    h('div', { class: 'rank-label' }, h('span', null, label), hint),
    chips({ items, value: filters[name], label, className: `rank-chips${items.length <= 3 ? ' chips-seg' : ''}`, onChange: value => choose({ [name]: value }) }));
  const attrs = name => ({ name, id: `rank-${name}`, class: 'input', value: filters[name] });
  const field = (name, label, props) => h('div', { class: 'field' }, h('label', { class: 'rank-label', for: `rank-${name}` }, label), h('input', { ...attrs(name), ...props }));

  const play = hasPlay() ? allAssets().find(a => a.kind === 'play') : null;
  const realAssets = allAssets().filter(a => a.kind !== 'play');
  const form = h('form', { class: 'card rank-filters' },
    group('mode', t('common.player'), [{ key: 'all', label: t('benchmark.all') }, { key: 'agent', label: t('benchmark.agent') }],
      infoTip({ label: t('benchmark.agent'), text: t('benchmark.agentInfo') })),
    group('kind', t('benchmark.games'), [{ key: 'all', label: t('benchmark.games') }, { key: 'cash', label: t('nav.cash') }, { key: 'tournament', label: t('nav.tournaments') }]),
    allAssets().length ? h('div', { class: 'rank-group rank-assets' },
      group('asset', t('benchmark.assets'), [{ key: '', label: t('benchmark.assets') }, ...realAssets.map(a => ({ key: a.id, label: assetLabel(a) }))]),
      play && toggle({ label: t('network.play'), checked: filters.asset === play.id, onChange: on => choose({ asset: on ? play.id : '' }) })) : null,
    group('sort', t('benchmark.sort'), [{ key: 'bb_per_100', label: 'BB/100' }, { key: 'net_bb', label: t('benchmark.net') },
      { key: 'hands', label: t('benchmark.hands') }, { key: 'last_played', label: t('benchmark.last') }, { key: 'name', label: t('common.player') }]),
    group('order', t('benchmark.order'), [{ key: 'desc', label: `↓ ${t('benchmark.desc')}` }, { key: 'asc', label: `↑ ${t('benchmark.asc')}` }]),
    h('div', { class: 'rank-fields' },
      field('player', t('benchmark.player'), { type: 'search', dir: 'auto' }),
      field('from', t('benchmark.from'), { type: 'date', min: '1970-01-01' }),
      field('to', t('benchmark.to'), { type: 'date', min: '1970-01-01' }),
      field('min_hands', t('benchmark.min'), { type: 'number', min: 1, placeholder: '1' }),
      h('div', { class: 'rank-actions' },
        button({ type: 'submit', label: t('benchmark.apply'), icon: 'filter', variant: 'primary', collapse: false }),
        button({ label: t('benchmark.reset'), icon: 'refresh', iconOnly: true, onclick: () => {
          if (location.search) go('/benchmarks');
          else form.reset();
        } }))));
  function typed() {
    const data = new FormData(form);
    return Object.fromEntries(['player', 'from', 'to', 'min_hands'].map(name => [name, data.get(name) ?? '']));
  }

  const total = h('span', { class: 'metric' }, sk('line', 'rank-total'));
  const output = h('section', { class: 'rank-results', 'aria-live': 'polite' });
  render(host, h('div', { class: 'page benchmarks' },
    h('header', { class: 'poster poster-leaderboard' },
      h('div', { class: 'poster-type' }, h('p', null, roomTagline()), h('h1', null, t('benchmark.title')),
        h('div', { class: 'totals' }, total))),
    h('p', { class: 'rank-explanation' }, t('benchmark.intro')),
    form, filters.mode === 'agent' && h('p', { class: 'rank-explanation' }, t('benchmark.agentInfo')), output));

  const { from, to } = form.elements;
  function validate() {
    to.setCustomValidity(from.value && to.value && to.value < from.value ? t('benchmark.dates') : '');
    return form.reportValidity();
  }
  form.addEventListener('input', () => to.setCustomValidity(''));
  form.addEventListener('submit', event => {
    event.preventDefault();
    if (validate()) choose({});
  });

  let active = true;
  let fading = null;
  // The new sheet is laid over the placeholder, which fades out: no jump, no flash.
  function show(next) {
    fading?.remove();
    const old = output.firstElementChild;
    if (!old || reducedMotion() || !old.classList.contains('is-loading') || !next.animate) return render(output, next);
    output.classList.add('is-swapping');
    output.append(next);
    next.classList.add('rank-in');
    old.classList.add('rank-out');
    fading = old;
    const done = () => {
      if (fading === old) fading = null;
      old.remove();
      next.classList.remove('rank-in');
      output.classList.remove('is-swapping');
    };
    old.addEventListener('animationend', done, { once: true });
    setTimeout(done, 400);
  }
  async function load() {
    if (!output.querySelector('.is-loading')) show(placeholder(offset));
    try {
      const data = await fetchBenchmarks(benchmarkQuery(new URLSearchParams(filters), offset));
      if (!active) return;
      render(total, data.total ? [h('b', null, fmtInt(data.total)), h('small', null, t('tournament.players'))] : null);
      if (offset && !data.players.length) go(benchmarkPath(filters, 0), { replace: true });
      else show(results(data, offset, path));
    } catch (error) {
      if (!active) return;
      render(total);
      render(output, h('div', { class: 'rank-sheet' }, errorText(error), button({ label: t('common.tryAgain'), icon: 'refresh', onclick: load })));
    }
  }
  if (validate()) load();
  return { destroy() { active = false; } };
}
