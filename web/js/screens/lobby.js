// The lobby: cash games and tournaments. It lists *games* (tables grouped by
// asset, stakes and size, from GET /v1/games), never thousands of tables:
// a player picks a game and is seated at a random table with a free seat.
// Filters are chips and a search box. A game opens in place (a side pane on
// wide screens, the whole panel on phones), never in a modal.

import * as api from '../core/api.js';
import { h, keyed, render, s } from '../core/dom.js';
import { assetLabel, fmtCompact, fmtInt, isOnchain, money, networkOf, PLAY_NETWORK, plural, tokenAmount } from '../core/format.js';
import { setMeta } from '../core/meta.js';
import { go, href } from '../core/router.js';
import { session, sessionChanged } from '../core/session.js';
import { account, allAssets, assetById, lobbyFeed, refreshAccount, tableFeed } from '../core/store.js';
import { brandMark, roomName } from '../ui/brand.js';
import { amountControl, avatar, busy, chips, emptyState, fail, searchField, segmented, sk, skeleton, skRow, tokenMark } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { joinPanel } from '../ui/join.js';

// Filters survive navigation within the session.
const filters = { network: 'all', format: 'any', query: '', sort: 'stakes', status: 'open' };
// On short screens the secondary filters sit behind a toggle (see lobby.css).
let filtersOpen = false;

const FORMATS = [
  { key: 'any', label: 'Any size' },
  { key: 'hu', label: 'Heads-up', test: (n) => n === 2 },
  { key: 'short', label: '3-6 max', test: (n) => n >= 3 && n <= 6 },
  { key: 'full', label: 'Full ring', test: (n) => n >= 7 },
];

const STATUSES = [
  { key: 'open', label: 'Registering', test: (t) => t.phase === 'registering' },
  { key: 'running', label: 'Running', test: (t) => t.phase === 'running' },
  { key: 'done', label: 'Finished', test: (t) => t.phase === 'finished' || t.phase === 'cancelled' },
  { key: 'all', label: 'All', test: () => true },
];

const gameTitle = (g) => g.preset ?? `${assetById(g.asset)?.symbol ?? g.asset} ${fmtCompact(g.small_blind)}/${fmtCompact(g.big_blind)}`;
const formatLabel = (seats) => (seats === 2 ? 'Heads-up' : `${seats}-max`);

function networks() {
  const seen = new Map();
  for (const a of allAssets()) {
    const n = networkOf(a);
    if (!seen.has(n)) seen.set(n, a.chain_id ?? -1);
  }
  return [...seen.keys()].sort((x, y) => (x === PLAY_NETWORK) - (y === PLAY_NETWORK) || x.localeCompare(y));
}

function matchesQuery(asset, text) {
  if (!filters.query) return true;
  return `${text} ${asset?.symbol ?? ''} ${networkOf(asset)}`.toLowerCase().includes(filters.query);
}

// ----- tiles ---------------------------------------------------------------------

/** A small felt with one dot per seat; `filled` dots are taken. */
function miniTable(seats, filled) {
  const dots = [];
  for (let i = 0; i < seats; i += 1) {
    const t = Math.PI / 2 + (i / seats) * Math.PI * 2;
    dots.push(s('circle', { class: i < filled ? 'mt-dot taken' : 'mt-dot', cx: (50 + Math.cos(t) * 42).toFixed(1), cy: (30 + Math.sin(t) * 24).toFixed(1), r: '4.2' }));
  }
  return s('svg', { class: 'mini-table', viewBox: '0 0 100 60', 'aria-hidden': 'true' }, s('ellipse', { class: 'mt-felt', cx: '50', cy: '30', rx: '40', ry: '22' }), dots);
}

function gameTile(g, selected) {
  const asset = assetById(g.asset);
  const perTable = g.tables ? Math.round(g.players / g.tables) : 0;
  return h(
    'a',
    { class: `tile game-tile${selected ? ' selected' : ''}`, href: href('cash', g.id), role: 'listitem', 'aria-current': selected ? 'true' : null },
    h('div', { class: 'tile-top' }, tokenMark(asset), h('span', { class: 'tile-asset' }, h('strong', null, asset?.symbol ?? g.asset), h('small', null, networkOf(asset))), h('span', { class: 'pill' }, formatLabel(g.seats))),
    h(
      'div',
      { class: 'tile-mid' },
      h('div', { class: 'stakes' }, h('span', { class: 'stakes-blinds' }, `${fmtCompact(g.small_blind)}/${fmtCompact(g.big_blind)}`), h('span', { class: 'stakes-label' }, g.preset ?? 'Private game')),
      miniTable(g.seats, perTable),
    ),
    h(
      'div',
      { class: 'tile-foot' },
      h('span', null, icon('users'), fmtInt(g.players)),
      h('span', null, icon('layers'), fmtInt(g.tables)),
      h('span', { class: g.free_seats ? 'ok' : 'muted' }, icon('seat'), g.free_seats ? `${fmtInt(g.free_seats)} open` : 'New table on join'),
    ),
  );
}

function tournamentTile(t) {
  const asset = assetById(t.asset);
  const fill = t.max_entrants ? t.entrants / t.max_entrants : 0;
  const phase = { registering: 'Registering', running: 'Running', finished: 'Finished', cancelled: 'Cancelled' }[t.phase];
  return h(
    'a',
    { class: `tile tourney-tile phase-${t.phase}`, href: href('tournament', t.id), role: 'listitem' },
    h('div', { class: 'tile-top' }, tokenMark(asset), h('span', { class: 'tile-asset' }, h('strong', null, t.name), h('small', null, assetLabel(asset))), h('span', { class: `pill pill-${t.phase}` }, phase)),
    h(
      'div',
      { class: 'tile-mid tourney-mid' },
      h('div', { class: 'tt-figure' }, h('small', null, 'Prize pool'), h('strong', null, money(t.prize_pool || t.entry_fee * t.max_entrants, asset, { compact: true })), h('small', null, t.prize_pool ? 'now' : 'when full')),
      h('div', { class: 'tt-figure' }, h('small', null, 'Buy-in'), h('strong', null, t.fee ? `${fmtCompact(t.entry_fee)}+${fmtCompact(t.fee)}` : fmtCompact(t.entry_fee)), h('small', null, `${fmtCompact(t.starting_stack)} stack`)),
    ),
    h(
      'div',
      { class: 'tt-progress' },
      h('div', { class: 'bar', role: 'progressbar', 'aria-valuemin': '0', 'aria-valuemax': String(t.max_entrants), 'aria-valuenow': String(t.entrants), vars: { fill: `${Math.round(fill * 100)}%` } }),
      h('span', null, t.phase === 'running' ? `${fmtInt(t.alive)} of ${fmtInt(t.entrants)} left | ${plural(t.tables, 'table')}` : `${fmtInt(t.entrants)} / ${fmtInt(t.max_entrants)} players`),
    ),
  );
}

/** A placeholder shaped like a cash or tournament tile. */
export function tileSkeleton(section) {
  const mid =
    section === 'cash'
      ? h('div', { class: 'tile-mid' }, h('div', { class: 'sk-stack' }, sk('line', 'xl w-50'), sk('line', 'w-40')), sk('circle', 'sk-mini'))
      : h('div', { class: 'tile-mid tourney-mid' }, h('div', { class: 'sk-stack' }, sk('line', 'w-60'), sk('line', 'lg w-80')), h('div', { class: 'sk-stack' }, sk('line', 'w-60'), sk('line', 'lg w-80')));
  const foot = section === 'cash' ? h('div', { class: 'sk-row' }, sk('line', 'w-20'), sk('line', 'w-20'), sk('line', 'w-30')) : h('div', { class: 'sk-stack' }, sk('line'), sk('line', 'w-40'));
  return h('div', { class: 'tile tile-skeleton', role: 'listitem', 'aria-hidden': 'true' }, h('div', { class: 'tile-top' }, skRow('circle', ['w-40', 'w-60']), sk('pill')), mid, foot);
}

// ----- my games strip ------------------------------------------------------------------

function mineStrip() {
  const games = account.value?.me?.games;
  const tables = games?.tables ?? [];
  const tourneys = games?.tournaments ?? [];
  if (!tables.length && !tourneys.length) return null;
  return h(
    'nav',
    { class: 'mine', 'aria-label': 'Your games' },
    h('span', { class: 'mine-label' }, 'Playing now'),
    h(
      'div',
      { class: 'mine-row' },
      tables.map((t) =>
        h('a', { class: 'mine-chip', href: href('table', t.id) }, tokenMark(assetById(t.asset)), h('span', null, h('strong', null, t.name), h('small', null, t.leaving ? 'Leaving after this hand' : `Seat ${t.seat + 1}`)), icon('chevron')),
      ),
      tourneys.map((t) =>
        h(
          'a',
          { class: 'mine-chip', href: t.table === null || t.table === undefined ? href('tournament', t.id) : href('tournament', t.id, 'table', t.table) },
          icon('trophy'),
          h('span', null, h('strong', null, t.name), h('small', null, t.phase === 'running' ? `Table ${t.table + 1}` : 'Registered')),
          icon('chevron'),
        ),
      ),
    ),
  );
}

// ----- game detail ------------------------------------------------------------------------

function gameDetail(g, { onClose }) {
  const asset = assetById(g.asset);
  const pane = h('div', { class: 'detail' });
  const body = h('div', { class: 'detail-body' });
  const action = h('div', { class: 'detail-action' });
  let control = null;

  const factsEl = h('dl', { class: 'facts' });
  function paintFacts() {
    const facts = [
      ['Blinds', `${fmtInt(g.small_blind)} / ${fmtInt(g.big_blind)}`, isOnchain(asset) ? `${tokenAmount(g.small_blind, asset)} / ${tokenAmount(g.big_blind, asset)} ${asset.symbol}` : 'chips'],
      ['Buy-in', `${fmtInt(g.min_buy_in)} to ${fmtInt(g.max_buy_in)}`, `${Math.round(g.min_buy_in / g.big_blind)}-${Math.round(g.max_buy_in / g.big_blind)} big blinds`],
      ['Table', formatLabel(g.seats), `${plural(g.tables, 'table')} running`],
      ['Players', fmtInt(g.players), g.free_seats ? `${plural(g.free_seats, 'seat')} open` : 'A new table opens for you'],
    ];
    render(factsEl, facts.map(([k, v, sub]) => h('div', { class: 'fact' }, h('dt', null, k), h('dd', null, v, h('small', null, sub)))));
  }
  paintFacts();

  render(
    pane,
    h(
      'header',
      { class: 'detail-head' },
      h('button', { type: 'button', class: 'icon-btn detail-close', 'aria-label': 'Back to games', onclick: onClose }, icon('back')),
      tokenMark(asset, 'lg'),
      h('div', { class: 'detail-title' }, h('h2', null, gameTitle(g)), h('p', null, `${assetLabel(asset)} | No-Limit Hold'em | ${formatLabel(g.seats)}`)),
    ),
    factsEl,
    body,
    action,
  );

  // Anyone may watch, signed in or not.
  function watchButton() {
    const watch = h('button', { type: 'button', class: 'btn btn-ghost btn-block' }, icon('eye'), 'Watch a table');
    watch.addEventListener('click', () => busy(watch, () => watchGame(g)));
    return watch;
  }

  function paintAction() {
    if (!session.signedIn) {
      control = null;
      keyed(body, 'join', () => joinPanel({ title: 'Join the room to play', intro: 'Pick a table name to take a seat. No e-mail, no password: your device keeps a private key.', onReady: () => paintAction() }));
      render(action, watchButton());
      return;
    }
    if (!account.value) {
      keyed(body, 'loading', () => skeleton('Loading your balance', [h('div', { class: 'section-row' }, sk('line', 'lg w-30'), sk('line', 'w-40')), h('div', { class: 'sk-row' }, sk('btn', 'w-30'), sk('btn', 'w-30'), sk('btn', 'w-30')), sk('line'), sk('btn', 'lg')]));
      return;
    }
    // One seat per game: a player already at one of its tables is sent there.
    const mine = account.value.me.games?.tables?.find((t) => t.game === g.id);
    if (mine) {
      control = null;
      keyed(body, `seated:${mine.id}`, () =>
        h(
          'div',
          { class: 'detail-section notice' },
          icon('seat'),
          h('div', null, h('strong', null, `You play this game at ${mine.name}`), h('p', null, mine.leaving ? 'You leave that table when its hand ends; then you can sit here again.' : 'One seat per game: go back to your table, or leave it to sit at another.')),
        ),
      );
      render(action, h('a', { class: 'btn btn-primary btn-block btn-lg', href: href('table', mine.id) }, icon('seat'), 'Go to your table'), watchButton());
      return;
    }
    const balance = account.balance(g.asset);
    const max = Math.min(g.max_buy_in, balance);
    if (max < g.min_buy_in) {
      control = null;
      keyed(body, `short:${balance}`, () =>
        h(
          'div',
          { class: 'detail-section notice' },
          icon('info'),
          h('div', null, h('strong', null, 'Not enough balance'), h('p', null, `The minimum buy-in is ${money(g.min_buy_in, asset, { mode: 'coin' })}. You have ${money(balance, asset, { mode: 'coin' })}.`)),
        ),
      );
      render(action, isOnchain(asset) ? h('a', { class: 'btn btn-primary btn-block', href: `${href('cashier', 'deposit')}?asset=${encodeURIComponent(g.asset)}` }, icon('down_arrow'), `Deposit ${asset.symbol}`) : null, watchButton());
      return;
    }
    const presets = [
      { label: 'Min', value: g.min_buy_in },
      { label: '100 BB', value: Math.min(max, Math.max(g.min_buy_in, g.big_blind * 100)) },
      { label: 'Max', value: max },
    ];
    if (keyed(body, `buy:${max}`, () => {
      control = amountControl({ min: g.min_buy_in, max, value: Math.min(max, Math.max(g.min_buy_in, g.big_blind * 100)), asset, presets, label: 'Buy-in' });
      return h('div', { class: 'detail-section' }, h('div', { class: 'section-row' }, h('h3', null, 'Buy-in'), h('span', { class: 'muted' }, `Balance ${money(balance, asset, { mode: 'coin' })}`)), control.el);
    })) {
      const sit = h('button', { type: 'button', class: 'btn btn-primary btn-block btn-lg' }, icon('seat'), 'Take a seat');
      sit.addEventListener('click', () =>
        busy(sit, async () => {
          try {
            const view = await api.post('/v1/tables/seat', { game: g.id, buy_in: control.value });
            tableFeed(view.id).offer(view);
            refreshAccount();
            go(href('table', view.id));
          } catch (error) {
            // Seated here from another tab or device: the account update shows the way to that table.
            if (error.code === 'already_seated') refreshAccount();
            throw error;
          }
        }),
      );
      render(action, sit, watchButton());
    }
  }

  paintAction();
  const offAccount = account.changed.on(paintAction);
  const offSession = sessionChanged.on(paintAction);
  return {
    el: pane,
    update(next) {
      g = next;
      paintFacts();
    },
    destroy: () => (offAccount(), offSession()),
  };
}

async function watchGame(g) {
  const tables = await api.get(`/v1/tables?asset=${encodeURIComponent(g.asset)}&limit=200`);
  const same = tables.filter((t) => (g.preset ? t.lobby === g.preset : t.lobby === null && t.big_blind === g.big_blind && t.seats === g.seats));
  same.sort((a, b) => b.occupied - a.occupied);
  if (!same.length) {
    fail({ message: 'No table of this game is open right now.' });
    return;
  }
  go(href('table', same[0].id));
}

// ----- screen -----------------------------------------------------------------------------

export function mountLobby(root, route) {
  let section = route.section;
  let selected = route.game ?? null;
  let detail = null;
  let data = null;

  const head = h('header', { class: 'lobby-head' });
  const mine = h('div', { class: 'mine-slot' });
  const tools = h('div', { class: 'lobby-tools' });
  const grid = h('div', { class: 'lobby-grid', role: 'list', 'aria-live': 'polite' });
  const pane = h('aside', { class: 'lobby-pane', 'aria-label': 'Game details' });
  const list = h('div', { class: 'lobby-list' }, grid);
  const layout = h('div', { class: 'lobby' }, head, mine, tools, h('div', { class: 'lobby-main' }, list, pane));
  render(root, layout);

  function paintHead() {
    render(
      head,
      h('a', { class: 'lobby-brand', href: '/', 'aria-label': `${roomName()} lobby` }, brandMark(), h('span', null, roomName())),
      segmented({
        label: 'Game type',
        className: 'lobby-switch',
        value: section,
        items: [
          { key: 'cash', label: 'Cash games', icon: 'cash' },
          { key: 'tournaments', label: 'Tournaments', icon: 'trophy' },
        ],
        onChange: (key) => go(key === 'cash' ? '/' : '/tournaments'),
      }),
      session.signedIn
        ? h('a', { class: 'me-capsule lobby-profile', href: '/profile', 'aria-label': 'Your profile' }, avatar(session.name, session.id), h('span', null, session.name))
        : h('a', { class: 'btn btn-primary btn-sm lobby-profile', href: '/profile' }, 'Join'),
    );
  }

  function paintTools() {
    const nets = networks();
    const source = section === 'cash' ? data?.games ?? [] : data?.tournaments ?? [];
    const count = (n) => source.filter((x) => networkOf(assetById(x.asset)) === n).length;
    const narrowed = (filters.network !== 'all') + (section === 'cash' ? filters.format !== 'any' : filters.status !== 'all');
    const toggleFilters = h(
      'button',
      {
        type: 'button',
        class: 'btn btn-ghost btn-sm tools-toggle',
        'aria-expanded': String(filtersOpen),
        'aria-controls': 'lobby-filters',
        onclick: () => {
          filtersOpen = !filtersOpen;
          paintTools();
        },
      },
      icon('filter'),
      'Filters',
      narrowed ? h('span', { class: 'chip-count' }, String(narrowed)) : null,
    );
    tools.classList.toggle('open', filtersOpen);
    render(
      tools,
      h(
        'div',
        { class: 'tools-bar' },
        searchField({
          placeholder: section === 'cash' ? 'Search token, network or stakes' : 'Search tournaments',
          value: filters.query,
          onInput: (q) => {
            filters.query = q;
            paintGrid();
          },
        }),
        toggleFilters,
      ),
      h(
        'div',
        { class: 'tools-more', id: 'lobby-filters' },
        chips({
          label: 'Network',
          value: filters.network,
          items: [{ key: 'all', label: 'All networks', count: source.length }, ...nets.map((n) => ({ key: n, label: n, count: count(n) }))],
          onChange: (key) => {
            filters.network = key;
            paintTools();
            paintGrid();
          },
        }),
        section === 'cash'
          ? chips({
              label: 'Table size',
              className: 'chips-seg',
              value: filters.format,
              items: FORMATS,
              onChange: (key) => {
                filters.format = key;
                paintTools();
                paintGrid();
              },
            })
          : chips({
              label: 'Status',
              className: 'chips-seg',
              value: filters.status,
              items: STATUSES,
              onChange: (key) => {
                filters.status = key;
                paintTools();
                paintGrid();
              },
            }),
      ),
    );
  }

  function visibleGames() {
    const format = FORMATS.find((f) => f.key === filters.format);
    return (data?.games ?? [])
      .filter((g) => {
        const asset = assetById(g.asset);
        return (
          (filters.network === 'all' || networkOf(asset) === filters.network) &&
          (!format.test || format.test(g.seats)) &&
          matchesQuery(asset, `${g.preset ?? ''} ${g.small_blind}/${g.big_blind}`)
        );
      })
      .sort((a, b) => {
        const mine = (x) => (account.balance(x.asset) >= x.min_buy_in ? 0 : 1);
        return mine(a) - mine(b) || b.players - a.players || a.big_blind - b.big_blind;
      });
  }

  function visibleTournaments() {
    const status = STATUSES.find((x) => x.key === filters.status);
    return (data?.tournaments ?? []).filter((t) => {
      const asset = assetById(t.asset);
      return (filters.network === 'all' || networkOf(asset) === filters.network) && status.test(t) && matchesQuery(asset, t.name);
    });
  }

  /** Resets the section filters when none of the results match. */
  function clearFilters() {
    const narrowed = filters.network !== 'all' || filters.query || (section === 'cash' ? filters.format !== 'any' : filters.status !== 'all');
    if (!narrowed) return null;
    return h(
      'button',
      {
        type: 'button',
        class: 'btn btn-ghost',
        onclick: () => {
          filters.network = 'all';
          filters.query = '';
          if (section === 'cash') filters.format = 'any';
          else filters.status = 'all';
          paintTools();
          paintGrid();
        },
      },
      icon('close'),
      'Clear filters',
    );
  }

  function paintGrid() {
    if (!data) {
      render(grid, Array.from({ length: 6 }, () => tileSkeleton(section)));
      return;
    }
    if (section === 'cash') {
      const games = visibleGames();
      render(
        grid,
        games.length
          ? games.map((g) => gameTile(g, g.id === selected))
          : emptyState({ iconName: 'cash', title: 'No games match', text: 'Try another network, size or search.', action: clearFilters() }),
      );
    } else {
      const ts = visibleTournaments();
      render(
        grid,
        ts.length
          ? ts.map(tournamentTile)
          : emptyState({ iconName: 'trophy', title: 'No tournaments here', text: 'Lobby tournaments reopen as soon as one starts. Try another filter.', action: clearFilters() }),
      );
    }
  }

  // A game that is not in the (capped) list is looked up by its id, so a
  // shared link opens it however many games the room runs.
  let lookup = { id: null, game: null, missing: false, failed: false };
  function lookUp(id, retry = false) {
    if (lookup.id === id && !retry) return;
    lookup = { id, game: null, missing: false, failed: false };
    api.fetchGame(id).then(
      (game) => {
        if (lookup.id !== id) return;
        lookup.game = game;
        paintDetail();
      },
      (error) => {
        if (lookup.id !== id) return;
        lookup.missing = error.status === 404;
        lookup.failed = !lookup.missing;
        paintDetail();
      },
    );
  }

  function currentGame() {
    if (section !== 'cash' || !selected) return null;
    const listed = (data?.games ?? []).find((g) => g.id === selected);
    if (listed) return listed;
    if (data) lookUp(selected);
    return lookup.id === selected ? lookup.game : null;
  }

  function paintDetail() {
    const game = currentGame();
    layout.classList.toggle('has-detail', Boolean(game));
    if (game) {
      if (pane.dataset.key === selected) {
        detail.update(game);
        return;
      }
      pane.dataset.key = selected;
      detail?.destroy();
      detail = gameDetail(game, { onClose: () => go('/') });
      render(pane, detail.el);
      setMeta({ title: gameTitle(game), description: `${gameTitle(game)}: ${formatLabel(game.seats)} No-Limit Hold'em, blinds ${fmtInt(game.small_blind)}/${fmtInt(game.big_blind)}. ${fmtInt(game.players)} playing now.`, path: `/cash/${encodeURIComponent(game.id)}` });
    } else {
      pane.dataset.key = '';
      detail?.destroy();
      detail = null;
      render(pane, section === 'cash' ? h('div', { class: 'pane-hint' }, brandMark(), h('p', null, data && selected && lookup.missing ? 'This game is not running any more.' : data && selected && lookup.failed ? 'Could not load this game.' : 'Choose a game to see its stakes and take a seat.'), data && selected && lookup.failed ? h('button', { type: 'button', class: 'btn btn-primary', onclick: () => lookUp(selected, true) }, 'Try again') : null) : null);
    }
  }

  function paintMine() {
    keyed(mine, JSON.stringify(account.value?.me?.games ?? null), () => mineStrip());
  }

  const offFeed = lobbyFeed().use((value) => {
    if (!value) return;
    data = value;
    paintTools();
    paintGrid();
    paintDetail();
  });
  const offAccount = account.changed.on(() => {
    paintMine();
    if (data) paintGrid();
  });
  const offSession = sessionChanged.on(paintHead);

  paintHead();
  paintMine();
  paintTools();
  paintGrid();
  paintDetail();
  layout.dataset.section = section;

  return {
    update(next) {
      if (next.name !== 'lobby') return false;
      const sectionChanged = next.section !== section;
      section = next.section;
      selected = next.game ?? null;
      layout.dataset.section = section;
      if (sectionChanged) {
        paintHead();
        paintTools();
      }
      paintGrid();
      paintDetail();
      return true;
    },
    destroy() {
      offFeed();
      offAccount();
      offSession();
      detail?.destroy();
    },
  };
}
