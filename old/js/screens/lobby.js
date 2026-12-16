// The lobby: cash games and tournaments. It lists *games* (tables grouped by
// asset, stakes and size, from GET /v1/games), never thousands of tables:
// a player picks a game and is seated at a random table with a free seat.
// One toolbar: a search that is a button until it is wanted, the table-size
// (or tournament status) filter as icons, a grid or list switch, and the network strip. A
// game opens in place (a side pane on wide screens, the whole panel on
// phones), never in a modal, and the pane has the same size for every game.

import * as api from '../core/api.js';
import { h, keyed, ltr, render } from '../core/dom.js';
import { assetLabel, compareText, fmtCompact, fmtInt, isOnchain, money, networkLabel, networkName, networkOf, PLAY_NETWORK, tokenAmount } from '../core/format.js';
import { t } from '../core/i18n.js';
import { setMeta } from '../core/meta.js';
import { hasPlay, inMode, playMoney } from '../core/mode.js';
import { go, href } from '../core/router.js';
import { session, sessionChanged } from '../core/session.js';
import { account, allAssets, assetById, lobbyFeed, refreshAccount, tableFeed } from '../core/store.js';
import { button, iconButton } from '../ui/button.js';
import { amountControl, busy, chips, emptyState, expandableSearch, phasePill, sk, skeleton, tokenMark } from '../ui/components.js';
import { chainOfNetwork } from '../ui/chains.js';
import { icon, tableIcon } from '../ui/icons.js';
import { inviteButton } from '../ui/invite.js';
import { openDeposit } from './cashier.js';
import { joinPanel } from '../ui/join.js';
import { infoTip, tip } from '../ui/tooltip.js';

// Filters survive navigation within the session. Lists are sorted by players;
// `view` is the compact list (the default) or the tiles grid.
const filters = { network: 'all', format: 'any', query: '', view: 'list', status: 'open' };

// Filter options. `label` is a message key: it is translated where it is drawn, so a language switch reaches it.
const FORMATS = [
  { key: 'any', label: 'lobby.format.any', icon: 'size_any' },
  { key: 'hu', label: 'lobby.format.hu', icon: 'size_hu', test: (n) => n === 2 },
  { key: 'short', label: 'lobby.format.short', icon: 'size_36', test: (n) => n >= 3 && n <= 6 },
  { key: 'full', label: 'lobby.format.full', icon: 'size_full', test: (n) => n >= 7 },
];

const STATUSES = [
  { key: 'open', label: 'phase.registering', icon: 'user_plus', test: (tn) => tn.phase === 'registering' },
  { key: 'running', label: 'phase.running', icon: 'play', test: (tn) => tn.phase === 'running' },
  { key: 'done', label: 'phase.finished', icon: 'trophy', test: (tn) => tn.phase === 'finished' || tn.phase === 'cancelled' },
  { key: 'all', label: 'tournament.all', icon: 'layers', test: () => true },
];

/** An option list with its labels translated. */
const labelled = (options) => options.map((option) => ({ ...option, label: t(option.label) }));

const gameTitle = (g) => g.preset ?? `${assetById(g.asset)?.symbol ?? g.asset} ${fmtCompact(g.small_blind)}/${fmtCompact(g.big_blind)}`;
const formatLabel = (seats) => (seats === 2 ? t('lobby.headsUp') : t('lobby.seatsMax', { seats }));

function networks() {
  const seen = new Set();
  for (const a of allAssets()) if (inMode(a.id)) seen.add(networkOf(a));
  return [...seen].sort((x, y) => (x === PLAY_NETWORK) - (y === PLAY_NETWORK) || compareText(x, y));
}

function matchesQuery(asset, text) {
  if (!filters.query) return true;
  return `${text} ${asset?.symbol ?? ''} ${networkOf(asset)} ${networkLabel(asset)}`.toLowerCase().includes(filters.query);
}

/** A small stat with an icon and a tooltip naming it: players, tables, seats. */
const figure = (iconName, value, tipText, className = '') => tip(h('span', { class: `tf ${className}`.trim() }, icon(iconName), h('span', { class: 'sr-only' }, `${tipText}: `), h('b', null, value)), tipText);

function gameFigures(g) {
  return [
    figure('users', fmtInt(g.players), t('lobby.playersNow')),
    figure('layers', fmtInt(g.tables), t('lobby.tablesLabel')),
    figure('seat', fmtInt(g.free_seats), t(g.free_seats ? 'lobby.openSeats' : 'lobby.noOpenSeat'), g.free_seats ? 'ok' : 'muted'),
  ];
}

// ----- tiles ---------------------------------------------------------------------
// Every tile, cash or tournament, is the same box: a header, one figure line
// and one foot line, so a grid of them is even whatever it holds.

function gameTile(g, selected) {
  const asset = assetById(g.asset);
  return h(
    'a',
    { class: `tile game-tile${selected ? ' selected' : ''}`, href: href('cash', g.id), 'aria-current': selected ? 'true' : null },
    h(
      'div',
      { class: 'tile-top' },
      tokenMark(asset),
      h('span', { class: 'tile-asset' }, h('strong', null, asset?.symbol ?? g.asset), h('small', null, networkLabel(asset))),
      tip(h('span', { class: 'tile-format' }, tableIcon(g.seats, 'soft'), h('b', null, formatLabel(g.seats))), t('lobby.seatsAt', { seats: g.seats })),
    ),
    h('div', { class: 'tile-mid' }, h('span', { class: 'stakes-blinds' }, `${fmtCompact(g.small_blind)}/${fmtCompact(g.big_blind)}`)),
    h('div', { class: 'tile-foot' }, ...gameFigures(g)),
  );
}

/** A tournament's players: those left of those entered while it runs, else the registered of its room. */
const tournamentPlayers = (tn) =>
  tn.phase === 'running'
    ? figure('users', `${fmtInt(tn.alive)}/${fmtInt(tn.entrants)}`, t('lobby.playersLeft', { alive: fmtInt(tn.alive), entrants: fmtInt(tn.entrants), count: tn.tables }))
    : figure('users', `${fmtInt(tn.entrants)}/${fmtInt(tn.max_entrants)}`, t('lobby.playersRegistered', { registered: fmtInt(tn.entrants), max: fmtInt(tn.max_entrants) }));

function tournamentTile(tn) {
  const asset = assetById(tn.asset);
  const fill = tn.max_entrants ? tn.entrants / tn.max_entrants : 0;
  return h(
    'a',
    { class: `tile tourney-tile phase-${tn.phase}`, href: href('tournament', tn.id) },
    h('div', { class: 'tile-top' }, tokenMark(asset), h('span', { class: 'tile-asset' }, h('strong', null, tn.name), h('small', null, assetLabel(asset))), phasePill(tn.phase)),
    h(
      'div',
      { class: 'tile-mid tourney-mid' },
      tip(h('div', { class: 'tt-figure' }, h('small', null, t('tournament.prizePool')), h('strong', null, money(tn.phase === 'cancelled' ? 0 : tn.prize_pool ?? tn.entry_fee * tn.entrants, asset, { compact: true }))), t('lobby.poolSoFar')),
      tip(h('div', { class: 'tt-figure' }, h('small', null, t('tournament.buyIn')), h('strong', null, tn.fee ? `${fmtCompact(tn.entry_fee)}+${fmtCompact(tn.fee)}` : fmtCompact(tn.entry_fee))), t('lobby.startingStack', { count: tn.starting_stack, amount: fmtCompact(tn.starting_stack) })),
    ),
    h(
      'div',
      { class: 'tile-foot' },
      h('div', { class: 'bar', role: 'progressbar', 'aria-label': t('tournament.registeredBar'), 'aria-valuemin': '0', 'aria-valuemax': String(tn.max_entrants), 'aria-valuenow': String(tn.entrants), vars: { fill: `${Math.round(fill * 100)}%` } }),
      tournamentPlayers(tn),
    ),
  );
}

// ----- rows (the compact list) -------------------------------------------------------
// The same facts as a tile, one line each: token and name, the stakes or the
// buy-in, and the figures. The list is the view for many games at once.

function gameRow(g, selected) {
  const asset = assetById(g.asset);
  return h(
    'a',
    { class: `row${selected ? ' selected' : ''}`, href: href('cash', g.id), 'aria-current': selected ? 'true' : null },
    tokenMark(asset),
    h('span', { class: 'row-asset' }, h('strong', null, asset?.symbol ?? g.asset), h('small', null, networkLabel(asset))),
    h('span', { class: 'row-stakes' }, `${fmtCompact(g.small_blind)}/${fmtCompact(g.big_blind)}`),
    h('span', { class: 'row-format' }, tableIcon(g.seats, 'soft'), h('b', null, formatLabel(g.seats))),
    h('span', { class: 'row-figs' }, ...gameFigures(g)),
    icon('chevron'),
  );
}

function tournamentRow(tn) {
  const asset = assetById(tn.asset);
  return h(
    'a',
    { class: 'row', href: href('tournament', tn.id) },
    tokenMark(asset),
    h('span', { class: 'row-asset' }, h('strong', null, tn.name), h('small', null, assetLabel(asset))),
    h('span', { class: 'row-stakes' }, tn.fee ? `${fmtCompact(tn.entry_fee)}+${fmtCompact(tn.fee)}` : fmtCompact(tn.entry_fee)),
    phasePill(tn.phase),
    h('span', { class: 'row-figs' }, tournamentPlayers(tn)),
    icon('chevron'),
  );
}

/** A placeholder row for the compact list, while the lobby loads. */
function rowSkeleton() {
  return h('div', { class: 'row row-skeleton', role: 'listitem', 'aria-hidden': 'true' }, sk('circle'), h('div', { class: 'sk-stack row-asset' }, sk('line', 'w-50'), sk('line', 'w-30')), sk('line', 'w-20'));
}

/** A placeholder with the tile's exact boxes. */
export function tileSkeleton(section) {
  const mid =
    section === 'cash'
      ? h('div', { class: 'tile-mid' }, sk('line', 'xl w-40'))
      : h('div', { class: 'tile-mid tourney-mid' }, h('div', { class: 'sk-stack' }, sk('line', 'w-60'), sk('line', 'lg w-80')), h('div', { class: 'sk-stack' }, sk('line', 'w-60'), sk('line', 'lg w-80')));
  return h(
    'div',
    { class: 'tile tile-skeleton', role: 'listitem', 'aria-hidden': 'true' },
    h('div', { class: 'tile-top' }, sk('circle'), h('div', { class: 'sk-stack' }, sk('line', 'w-50'), sk('line', 'w-30')), sk('pill')),
    mid,
    h('div', { class: 'tile-foot' }, sk('line', 'w-20'), sk('line', 'w-20'), sk('line', 'w-20')),
  );
}

// ----- my games strip ------------------------------------------------------------------

export function mineStrip() {
  const games = account.value?.me?.games;
  const tables = (games?.tables ?? []).filter((g) => inMode(g.asset));
  const tourneys = (games?.tournaments ?? []).filter((g) => inMode(g.asset));
  if (!tables.length && !tourneys.length) return null;
  return h(
    'nav',
    { class: 'mine', 'aria-label': t('lobby.playingNow') },
    tip(h('span', { class: 'mine-label', tabindex: '0', role: 'img', 'aria-label': t('lobby.playingNow') }, icon('bolt')), t('lobby.playingNow')),
    h(
      'div',
      { class: 'mine-row' },
      tables.map((tn) =>
        h('a', { class: 'mine-chip', href: href('table', tn.id) }, tokenMark(assetById(tn.asset)), h('span', null, h('strong', null, tn.name), h('small', null, t(tn.leaving ? 'lobby.leaving' : 'lobby.seat', { seat: tn.seat + 1 }))), icon('chevron')),
      ),
      tourneys.map((tn) =>
        h(
          'a',
          { class: 'mine-chip', href: tn.table === null || tn.table === undefined ? href('tournament', tn.id) : href('tournament', tn.id, 'table', tn.table) },
          icon('trophy'),
          h('span', null, h('strong', null, tn.name), h('small', null, tn.phase === 'running' ? t('tournament.tableNumber', { table: tn.table + 1 }) : t('tournament.registered'))),
          icon('chevron'),
        ),
      ),
    ),
  );
}

// ----- game detail ------------------------------------------------------------------------
// Keep the facts, buy-in (or sign-up) and actions in one scrollable pane.

export function gameDetail(g, { onClose }) {
  const asset = assetById(g.asset);
  const club = document.documentElement.hasAttribute('data-club');
  const occupancy = h('span', { class: 'occupancy' });
  const pane = h('div', { class: 'detail' });
  const body = h('div', { class: 'detail-body' });
  const action = h('div', { class: 'detail-action' });
  let control = null;

  const factsEl = h('dl', { class: 'facts' });
  function paintFacts() {
    const onchain = isOnchain(asset);
    const bb = (chips) => Math.round(chips / g.big_blind);
    const tables = t('lobby.tablesCount', { count: g.tables });
    const range = (low, high, separator) => {
      const amount = chips => club && onchain ? tokenAmount(chips, asset) : fmtCompact(chips);
      return ltr(`${amount(low)} ${separator} ${amount(high)}`);
    };
    const facts = [
      [t('tournament.blinds'), range(g.small_blind, g.big_blind, '/'), onchain && !club ? `${tokenAmount(g.small_blind, asset)} / ${tokenAmount(g.big_blind, asset)} ${asset.symbol}` : t('lobby.fact.blindsChips', { small: fmtInt(g.small_blind), big: fmtInt(g.big_blind) })],
      [t('tournament.buyIn'), range(g.min_buy_in, g.max_buy_in, '–'), t('lobby.fact.buyInWhy', { min: fmtInt(g.min_buy_in), max: fmtInt(g.max_buy_in), minBb: fmtInt(bb(g.min_buy_in)), maxBb: fmtInt(bb(g.max_buy_in)) })],
    ];
    if (club) {
      render(occupancy, icon('users'), t('tournament.players'), ' ', fmtInt(g.players));
      occupancy.dataset.tip = g.free_seats ? t('lobby.fact.openSeatsAt', { count: g.free_seats, tables }) : t('lobby.fact.allFull', { tables });
    } else facts.push(
      [t('tournament.players'), fmtInt(g.players), g.free_seats ? t('lobby.fact.openSeatsAt', { count: g.free_seats, tables }) : t('lobby.fact.allFull', { tables })],
      [t('lobby.fact.table'), formatLabel(g.seats), t('lobby.fact.seatsAtTable', { count: g.seats })],
    );
    render(factsEl, facts.map(([k, v, why]) => h('div', { class: 'fact' }, h('dt', null, k, infoTip({ text: why, label: t('common.about', { topic: k }) })), h('dd', null, v))));
  }
  paintFacts();

  render(
    pane,
    h(
      'header',
      { class: 'detail-head' },
      iconButton({ icon: 'back', label: t('lobby.backToGames'), variant: 'ghost', class: 'detail-close', onclick: onClose }),
      tokenMark(asset, 'lg'),
      club ? h('div', { class: 'detail-title' }, h('h2', null, assetLabel(asset)), h('p', null, formatLabel(g.seats), occupancy))
        : h('div', { class: 'detail-title' }, h('h2', null, gameTitle(g)), h('p', null, tableIcon(g.seats, 'soft'), h('span', null, `${assetLabel(asset)}, ${formatLabel(g.seats)}`))),
      inviteButton(href('cash', g.id)),
    ),
    factsEl,
    body,
    action,
  );

  // Anyone may watch, signed in or not.
  function watchButton({ block = false } = {}) {
    // Beside a main action it is just its icon (the pane is narrow); alone it has its words.
    const watch = button({ label: t('lobby.watch'), icon: 'eye', size: 'lg', block, iconOnly: !block, class: 'detail-watch' });
    watch.addEventListener('click', () => go(href('table', g.watch_table)));
    return watch;
  }

  // The notice says what is wrong in words: the title, then the sentence that explains it.
  const noticeBlock = (iconName, title, info) => h('div', { class: 'detail-notice' }, icon(iconName), h('div', { class: 'detail-notice-text' }, h('strong', null, title), h('p', null, info)));

  function paintAction() {
    if (!session.signedIn) {
      control = null;
      keyed(body, 'join', () => joinPanel({ title: t('lobby.joinTitle'), intro: t('lobby.joinInfo'), onReady: () => paintAction() }));
      render(action, watchButton({ block: true }));
      return;
    }
    if (!account.value) {
      control = null;
      keyed(body, 'loading', () => skeleton(t('lobby.loadingBalance'), [h('div', { class: 'section-row' }, sk('line', 'lg w-30'), sk('line', 'w-40')), h('div', { class: 'sk-row' }, sk('btn', 'w-30'), sk('btn', 'w-30'), sk('btn', 'w-30')), sk('line'), sk('btn')]));
      render(action, sk('btn', 'lg detail-sk-main'), sk('btn', 'lg detail-sk-side'));
      return;
    }
    // One seat per game: a player already at one of its tables is sent there.
    const mine = account.value.me.games?.tables?.find((tn) => tn.game === g.id);
    if (mine) {
      control = null;
      keyed(body, `seated:${mine.id}:${mine.leaving}`, () => noticeBlock('seat', t('lobby.playing', { table: mine.name }), t(mine.leaving ? 'lobby.playingLeaving' : 'lobby.playingInfo')));
      render(action, button({ label: t('lobby.goTable'), icon: 'seat', variant: 'primary', size: 'lg', href: href('table', mine.id), class: 'detail-main' }), watchButton());
      return;
    }
    const balance = account.balance(g.asset);
    const max = Math.min(g.max_buy_in, balance);
    if (max < g.min_buy_in) {
      control = null;
      keyed(body, `short:${balance}`, () => noticeBlock('info', t('lobby.short'), t('lobby.shortInfo', { min: money(g.min_buy_in, asset, { mode: 'coin' }), balance: money(balance, asset, { mode: 'coin' }) })));
      render(
        action,
        isOnchain(asset)
          ? button({ label: t('lobby.deposit', { symbol: asset.symbol }), icon: 'deposit', variant: 'primary', size: 'lg', collapse: false, 'aria-haspopup': 'dialog', onclick: () => openDeposit(g.asset, g.min_buy_in - balance), class: 'detail-main' })
          : button({ label: t('lobby.takeSeat'), icon: 'seat', variant: 'primary', size: 'lg', disabled: true, class: 'detail-main' }),
        watchButton(),
      );
      return;
    }
    const presets = [
      { label: t('lobby.presetMin'), value: g.min_buy_in },
      { label: '100 BB', value: Math.min(max, Math.max(g.min_buy_in, g.big_blind * 100)) },
      { label: t('lobby.presetMax'), value: max },
    ];
    if (keyed(body, `buy:${max}`, () => {
      control = amountControl({ min: g.min_buy_in, max, value: Math.min(max, Math.max(g.min_buy_in, g.big_blind * 100)), asset, presets, label: t('tournament.buyIn') });
      return h('div', { class: 'detail-section' }, h('div', { class: 'section-row' }, h('h3', null, t('tournament.buyIn')), h('span', { class: 'muted detail-balance' })), control.el);
    })) {
      const sit = button({ label: t('lobby.takeSeat'), icon: 'seat', variant: 'primary', size: 'lg', class: 'detail-main' });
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
    body.querySelector('.detail-balance').textContent = t('tournament.balance', { amount: money(balance, asset, { mode: 'coin' }) });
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

// ----- screen -----------------------------------------------------------------------------

export function mountLobby(root, route) {
  let section = route.section;
  let selected = route.game ?? null;
  let detail = null;
  let data = null;

  const title = h('h1', { class: 'sr-only' });
  const mine = h('div', { class: 'mine-slot' });
  const tools = h('div', { class: 'lobby-tools' });
  const grid = h('div', { class: 'lobby-grid', 'aria-live': 'polite' });
  const pane = h('aside', { class: 'lobby-pane', 'aria-label': t('lobby.details') });
  const list = h('div', { class: 'lobby-list' }, mine, grid);
  const layout = h('div', { class: 'lobby' }, title, tools, h('div', { class: 'lobby-main' }, list, pane));
  render(root, layout);

  // The search keeps its element (and focus) while the chips around it repaint.
  let search = null;
  const parts = { nets: null, seg: null, view: null };
  function swap(name, next) {
    if (parts[name]) parts[name].replaceWith(next);
    parts[name] = next;
    return next;
  }

  function paintTools() {
    const nets = networks();
    if (!nets.includes(filters.network)) filters.network = 'all';
    const source = (section === 'cash' ? data?.games ?? [] : data?.tournaments ?? []).filter((g) => inMode(g.asset));
    const count = (n) => source.filter((x) => networkOf(assetById(x.asset)) === n).length;
    const refresh = () => (paintTools(), paintGrid());
    const fresh = !search;
    search ??= expandableSearch({
      placeholder: t(section === 'cash' ? 'lobby.searchCash' : 'lobby.searchTourneys'),
      label: t('common.search'),
      value: filters.query,
      onInput: (q) => {
        filters.query = q;
        paintGrid();
      },
    });
    const viewHadFocus = document.activeElement === parts.view;
    const listView = filters.view === 'list';
    swap(
      'nets',
      chips({
        label: t('common.network'),
        className: 'tools-nets chips-compact',
        value: filters.network,
        items: [{ key: 'all', label: t('network.all'), chain: 'all', count: source.length }, ...nets.map((n) => ({ key: n, label: networkName(n), chain: chainOfNetwork(allAssets(), n), count: count(n) }))],
        onChange: (key) => {
          filters.network = key;
          refresh();
        },
      }),
    );
    swap(
      'seg',
      section === 'cash'
        ? chips({ label: t('lobby.tableSize'), className: 'tools-seg chips-seg chips-icons', value: filters.format, items: labelled(FORMATS), onChange: (key) => ((filters.format = key), refresh()) })
        : chips({ label: t('lobby.status'), className: 'tools-seg chips-seg chips-icons', value: filters.status, items: labelled(STATUSES), onChange: (key) => ((filters.status = key), refresh()) }),
    );
    // The icon is the view a tap switches to: a list from the tiles, tiles from the list.
    swap(
      'view',
      iconButton({
        icon: listView ? 'grid' : 'list',
        label: t(listView ? 'lobby.viewGrid' : 'lobby.viewList'),
        variant: 'secondary',
        class: 'tools-view',
        onclick: () => {
          filters.view = listView ? 'grid' : 'list';
          paintTools();
          paintGrid();
        },
      }),
    );
    parts.nets.hidden = nets.length < 2;
    if (fresh) render(tools, search.el, parts.nets, parts.seg, parts.view);
    if (viewHadFocus) parts.view.focus({ preventScroll: true });
  }

  function visibleGames() {
    const format = FORMATS.find((f) => f.key === filters.format);
    // Games you can sit at now come first, then the busiest.
    const affordable = (x) => (account.balance(x.asset) >= x.min_buy_in ? 0 : 1);
    return (data?.games ?? [])
      .filter((g) => {
        const asset = assetById(g.asset);
        return (
          inMode(g.asset) &&
          (filters.network === 'all' || networkOf(asset) === filters.network) &&
          (!format.test || format.test(g.seats)) &&
          matchesQuery(asset, `${g.preset ?? ''} ${g.small_blind}/${g.big_blind}`)
        );
      })
      .sort((a, b) => affordable(a) - affordable(b) || b.players - a.players || a.big_blind - b.big_blind || a.seats - b.seats);
  }

  function visibleTournaments() {
    const status = STATUSES.find((x) => x.key === filters.status);
    return (data?.tournaments ?? [])
      .filter((tn) => {
        const asset = assetById(tn.asset);
        return inMode(tn.asset) && (filters.network === 'all' || networkOf(asset) === filters.network) && status.test(tn) && matchesQuery(asset, tn.name);
      })
      .sort((a, b) => b.entrants - a.entrants || a.entry_fee - b.entry_fee);
  }

  /** Resets the section filters when none of the results match. */
  function clearFilters() {
    const narrowed = filters.network !== 'all' || filters.query || (section === 'cash' ? filters.format !== 'any' : filters.status !== 'all');
    if (!narrowed) return null;
    return button({
      label: t('lobby.clearFilters'),
      icon: 'close',
      variant: 'secondary',
      collapse: false,
      onclick: () => {
        filters.network = 'all';
        filters.query = '';
        search.input.value = '';
        search.close();
        if (section === 'cash') filters.format = 'any';
        else filters.status = 'all';
        paintTools();
        paintGrid();
      },
    });
  }

  function paintGrid() {
    const listView = filters.view === 'list';
    grid.classList.toggle('is-list', listView);
    if (!data) {
      render(grid, Array.from({ length: 6 }, () => (listView ? rowSkeleton() : tileSkeleton(section))));
      return;
    }
    const cash = section === 'cash';
    const items = cash ? visibleGames() : visibleTournaments();
    if (items.length) {
      render(grid, cash ? items.map((g) => (listView ? gameRow(g, g.id === selected) : gameTile(g, g.id === selected))) : items.map(listView ? tournamentRow : tournamentTile));
      return;
    }
    const filtered = (cash ? data.games : data.tournaments).some((g) => inMode(g.asset));
    const playHint = hasPlay() && !playMoney();
    render(grid, emptyState({
      iconName: cash ? 'cash' : 'trophy',
      title: t(cash ? 'lobby.noGames' : 'lobby.noTourneys'),
      text: t(filtered ? 'lobby.noMatches' : cash ? 'lobby.noCashInMode' : 'lobby.noTournamentsInMode'),
      action: [filtered ? clearFilters() : null, playHint ? h('a', { class: 'play-hint', href: href('profile') }, t('pref.playHint')) : null],
    }));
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

  /** The pane when no game is open: a hint, or why the game in the link is not there. */
  function paneHint() {
    if (section !== 'cash') return null;
    const missing = data && selected && lookup.missing;
    const failed = data && selected && lookup.failed;
    return h(
      'div',
      { class: 'pane-hint' },
      icon(failed ? 'warning' : missing ? 'close' : 'cash'),
      h('p', null, t(missing ? 'lobby.gameGone' : failed ? 'lobby.gameFailed' : 'lobby.pick')),
      failed ? button({ label: t('common.tryAgain'), icon: 'refresh', variant: 'primary', collapse: false, onclick: () => lookUp(selected, true) }) : null,
    );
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
      setMeta({ title: gameTitle(game), description: t('lobby.description', { game: gameTitle(game), format: formatLabel(game.seats), small: fmtInt(game.small_blind), big: fmtInt(game.big_blind), count: game.players }), path: `/cash/${encodeURIComponent(game.id)}` });
    } else {
      pane.dataset.key = '';
      detail?.destroy();
      detail = null;
      render(pane, paneHint());
    }
  }

  function paintMine() {
    keyed(mine, JSON.stringify(account.value?.me?.games ?? null), () => mineStrip());
  }

  function paintTitle() {
    title.textContent = t(section === 'cash' ? 'title.cashGames' : 'title.tournaments');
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

  paintTitle();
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
        paintTitle();
        search = null;
        parts.nets = parts.seg = parts.view = null;
        paintTools();
      }
      paintGrid();
      paintDetail();
      return true;
    },
    destroy() {
      offFeed();
      offAccount();
      detail?.destroy();
    },
  };
}
