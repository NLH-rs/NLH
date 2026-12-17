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
import { avatar, chips, emptyState, errorText, sk, tokenMark } from '../ui/components.js';
import { icon } from '../ui/icons.js';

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
  let offset = 0;
  let filters = readFilters(params);
  const read = next => {
    offset = /^\d+$/.test(next.get('offset')) ? Number(next.get('offset')) : 0;
    filters = readFilters(next);
  };
  read(params);
  const path = start => benchmarkPath(filters, start);
  // A filter change updates this screen in place (see `update`), so the page keeps its scroll position.
  const open = next => {
    if (next === location.pathname + location.search) load();
    else go(next, { scroll: false });
  };
  // A chip applies at once and keeps whatever else is typed in the form.
  const choose = patch => open(benchmarkPath({ ...filters, ...typed(), ...patch }, 0));
  // Every control repaints from `filters`, so the form follows the address without being rebuilt.
  const syncs = [];

  // The same icon pickers, mode switch and chip strips as Cash and Tournaments.
  const picker = (name, label, items) => {
    const el = h('div', { class: `format-picker rank-picker-${items.length}`, role: 'radiogroup', 'aria-label': label },
      items.map(item => h('label', null,
        h('input', { type: 'radio', name: `rank-${name}`, value: item.key, 'data-tip': item.tip ?? item.label, 'aria-label': item.label, checked: filters[name] === item.key,
          onchange() { choose({ [name]: item.key }); } }),
        icon(item.icon))));
    syncs.push(() => el.querySelectorAll('input').forEach(input => { input.checked = input.value === filters[name]; }));
    return el;
  };
  // Icon-only strips: each button's name is its tooltip and accessible label.
  const strip = (name, label, items) => {
    const el = h('div', { class: 'network-strip' },
      chips({ items, value: filters[name], label, className: 'chips-icons', onChange: value => choose({ [name]: value }) }));
    syncs.push(() => el.querySelectorAll('.chip').forEach((chip, i) => chip.setAttribute('aria-checked', String(items[i].key === filters[name]))));
    return el;
  };
  // A captioned box: the caption stays visible once a value is set, unlike a placeholder.
  const field = (name, label, props) => {
    const input = h('input', { name, id: `rank-${name}`, class: 'input', value: filters[name], ...props });
    syncs.push(() => { input.value = filters[name]; });
    return h('label', { class: 'rank-field', for: `rank-${name}` }, h('span', null, label), input);
  };
  const play = hasPlay() ? allAssets().find(a => a.kind === 'play') : null;
  const realAssets = allAssets().filter(a => a.kind !== 'play');
  const reset = () => (location.search ? go('/benchmarks', { scroll: false }) : form.reset());
  const practice = play ? h('button', { type: 'button', class: 'practice', 'aria-pressed': String(filters.asset === play.id), onclick: () => choose({ asset: filters.asset === play.id ? '' : play.id }) }, h('i'), t('network.play')) : null;
  if (practice) syncs.push(() => practice.setAttribute('aria-pressed', String(filters.asset === play.id)));
  const search = h('input', { name: 'player', class: 'search-input', type: 'search', dir: 'auto', value: filters.player, placeholder: t('benchmark.player'), 'aria-label': t('benchmark.player'), autocomplete: 'off', spellcheck: 'false', enterkeyhint: 'search' });
  syncs.push(() => { search.value = filters.player; });

  const form = h('form', { class: 'rank-filters' },
    h('div', { class: 'catalog-tools rank-tools' },
      h('label', { class: 'search' }, icon('search'), search),
      picker('mode', t('common.player'), [{ key: 'all', label: t('benchmark.all'), icon: 'users' }, { key: 'agent', label: t('benchmark.agent'), icon: 'agent', tip: `${t('benchmark.agent')}: ${t('benchmark.agentInfo')}` }]),
      picker('kind', t('benchmark.games'), [{ key: 'all', label: t('benchmark.games'), icon: 'layers' }, { key: 'cash', label: t('nav.cash'), icon: 'cash' }, { key: 'tournament', label: t('nav.tournaments'), icon: 'trophy' }]),
      picker('order', t('benchmark.order'), [{ key: 'desc', label: `${t('benchmark.order')}: ${t('benchmark.desc')}`, icon: 'down_arrow' }, { key: 'asc', label: `${t('benchmark.order')}: ${t('benchmark.asc')}`, icon: 'up_arrow' }]),
      practice,
      button({ type: 'submit', label: t('benchmark.apply'), icon: 'check', iconOnly: true, variant: 'ghost', class: 'view-switch' })),
    h('div', { class: 'rank-strips' },
      realAssets.length ? strip('asset', t('benchmark.assets'), [{ key: '', label: t('benchmark.assets'), icon: 'grid' }, ...realAssets.map(a => ({ key: a.id, label: assetLabel(a), mark: tokenMark(a) }))]) : null,
      strip('sort', t('benchmark.sort'), [{ key: 'bb_per_100', label: 'BB/100', icon: 'bolt' }, { key: 'net_bb', label: t('benchmark.net'), icon: 'chip' },
        { key: 'hands', label: t('benchmark.hands'), icon: 'hash' }, { key: 'last_played', label: t('benchmark.last'), icon: 'clock' }, { key: 'name', label: t('common.player'), icon: 'profile' }])),
    h('div', { class: 'catalog-tools rank-dates' },
      field('from', t('benchmark.from'), { type: 'date', min: '1970-01-01' }),
      field('to', t('benchmark.to'), { type: 'date', min: '1970-01-01' }),
      field('min_hands', t('benchmark.min'), { type: 'number', min: 1, inputmode: 'numeric', placeholder: '1' }),
      button({ label: t('benchmark.reset'), icon: 'refresh', iconOnly: true, variant: 'ghost', class: 'view-switch', onclick: reset })));
  function typed() {
    const data = new FormData(form);
    return Object.fromEntries(['player', 'from', 'to', 'min_hands'].map(name => [name, data.get(name) ?? '']));
  }

  const totalSkeleton = () => [sk('line', 'rank-total-n'), sk('line', 'rank-total-l')];
  const total = h('span', { class: 'metric' }, totalSkeleton());
  const output = h('section', { class: 'rank-results', 'aria-live': 'polite' });
  render(host, h('div', { class: 'catalog benchmarks' },
    h('header', { class: 'poster poster-leaderboard' },
      h('div', { class: 'poster-type' }, h('p', null, roomTagline()), h('h1', null, t('benchmark.title')),
        h('div', { class: 'totals' }, total))),
    form, output));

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
  let latest = 0;
  async function load() {
    const mine = ++latest;
    if (!output.querySelector('.is-loading')) show(placeholder(offset));
    try {
      const data = await fetchBenchmarks(benchmarkQuery(new URLSearchParams(filters), offset));
      if (!active || mine !== latest) return;
      render(total, [h('b', null, fmtInt(data.total)), h('small', null, t('tournament.players'))]);
      if (offset && !data.players.length) go(benchmarkPath(filters, 0), { replace: true });
      else show(results(data, offset, path));
    } catch (error) {
      if (!active || mine !== latest) return;
      render(total, totalSkeleton());
      render(output, h('div', { class: 'rank-sheet' }, errorText(error), button({ label: t('common.tryAgain'), icon: 'refresh', onclick: load })));
    }
  }
  if (validate()) load();
  return {
    update(next) {
      read(next.params);
      syncs.forEach(sync => sync());
      if (validate()) load();
      return true;
    },
    destroy() { active = false; },
  };
}
