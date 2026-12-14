import { fetchGame } from '../core/api.js';
import { h, keyed, ltr, render } from '../core/dom.js';
import { assetLabel, fmtCompact, fmtInt, money, networkLabel, networkName, networkOf } from '../core/format.js';
import { t } from '../core/i18n.js';
import { setMeta } from '../core/meta.js';
import { hasPlay, inMode, playMoney, setPlayMoney } from '../core/mode.js';
import { go, href } from '../core/router.js';
import { account, allAssets, assetById, lobbyFeed } from '../core/store.js';
import { roomTagline } from '../ui/brand.js';
import { button, iconButton } from '../ui/button.js';
import { chainOfNetwork } from '../ui/chains.js';
import { chips, emptyState, phasePill, searchField, sk, tokenMark } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { gameDetail, mineStrip } from './seat-flow.js';

const sections = {
  cash: ['lobby.format.any', 'lobby.format.hu', 'lobby.format.short', 'lobby.format.full'],
  tournaments: ['tournament.all', 'phase.registering', 'phase.running', 'phase.finished'],
};
const choices = {
  cash: { query: '', type: 0, sort: 'players' },
  tournaments: { query: '', type: 0, sort: 'players' },
};
let compact = false;

function group(item, cash) {
  if (cash) return item.seats === 2 ? 1 : item.seats <= 6 ? 2 : 3;
  return item.phase === 'registering' ? 1 : item.phase === 'running' ? 2 : 3;
}

function select(label, options, value, onChange) {
  const field = h('select', { 'aria-label': label, onchange: () => onChange(field.value) },
    options.map(([key, text]) => h('option', { value: key }, text)));
  field.value = value;
  return field;
}

const stat = (name, value) => h('span', { class: 'metric' }, h('small', null, t(name)), h('b', null, value));
const format = n => n === 2 ? t('lobby.headsUp') : t('lobby.seatsMax', { seats: n });

function ticket(item, cash) {
  const asset = assetById(item.asset);
  const target = href(cash ? 'cash' : 'tournament', item.id);
  const price = cash ? `${fmtCompact(item.small_blind)} / ${fmtCompact(item.big_blind)}` :
    `${fmtCompact(item.entry_fee)}${item.fee ? ` + ${fmtCompact(item.fee)}` : ''}`;
  const secondary = cash ? `${fmtCompact(item.min_buy_in)} – ${fmtCompact(item.max_buy_in)}` :
    money(item.phase === 'cancelled' ? 0 : item.prize_pool ?? item.entry_fee * item.entrants, asset, { compact: true });
  return h('a', { class: 'ticket', href: target, 'aria-haspopup': cash ? 'dialog' : null },
    h('span', { class: 'ticket-head' }, tokenMark(asset),
      h('span', { class: 'asset-copy' },
        h('strong', null, cash ? asset.symbol : item.name),
        h('small', null, cash ? networkLabel(asset) : assetLabel(asset)))),
    cash ? h('span', { class: 'format', 'data-size': group(item, true) }, format(item.seats)) : phasePill(item.phase),
    stat(cash ? 'tournament.blinds' : 'tournament.buyIn', ltr(price)),
    stat(cash ? 'tournament.buyIn' : 'tournament.prizePool', ltr(secondary)),
    h('span', { class: 'ticket-foot' },
      h('span', { class: 'occupancy' }, icon('users'),
        h('span', { class: 'sr-only' }, t('tournament.players')),
        cash ? fmtInt(item.players) : item.phase === 'running' ?
          `${fmtInt(item.alive)}/${fmtInt(item.entrants)}` : `${fmtInt(item.entrants)}/${fmtInt(item.max_entrants)}`),
      cash ? h('span', { class: 'seats' }, t('lobby.openSeats'), ' ', fmtInt(item.free_seats)) :
        h('span', { class: 'bar', vars: { fill: `${100 * item.entrants / Math.max(1, item.max_entrants)}%` } }),
      icon('chevron')));
}

export function tileSkeleton() {
  return h('div', { class: 'ticket placeholder', 'aria-hidden': 'true' },
    sk('circle'), sk('pill'), sk('line', 'lg'), sk('line'), sk('line', 'w-50'));
}

// Keep the catalog mounted under a deep-linked seat sheet. A slow lookup
// must not replace a newer selection or recreate a live buy-in control.
function seatSheet(root) {
  const sheet = h('dialog', { class: 'seat-sheet', 'aria-label': t('lobby.details') });
  const body = h('div');
  sheet.append(body);
  const toasts = document.getElementById('toasts');
  root.append(sheet);
  let selected, detail, requested, opener;
  const back = () => go('/cash');
  sheet.addEventListener('cancel', event => { event.preventDefault(); back(); });
  function reset() {
    detail?.destroy();
    detail = requested = selected = null;
    if (toasts.parentElement === sheet) document.body.append(toasts);
    sheet.close();
  }
  function show(game) {
    if (detail) return detail.update(game);
    detail = gameDetail(game, { onClose: back });
    render(body, detail.el);
    setMeta({
      title: game.preset ?? `${assetById(game.asset)?.symbol ?? game.asset} ${game.small_blind}/${game.big_blind}`,
      path: href('cash', game.id),
      description: t('lobby.description', { game: game.preset ?? game.asset, format: format(game.seats),
        small: fmtInt(game.small_blind), big: fmtInt(game.big_blind), count: game.players }),
    });
    sheet.querySelector('.detail-close')?.focus({ preventScroll: true });
  }
  async function lookup(id) {
    const request = requested = fetchGame(id);
    try {
      const game = await request;
      if (request === requested && !detail) show(game);
    } catch (error) {
      if (request !== requested || detail) return;
      render(body, h('p', { role: 'alert' }, t(error.status === 404 ? 'lobby.gameGone' : 'lobby.gameFailed')),
        button({ label: t('lobby.backToGames'), icon: 'back', onclick: back }),
        button({ label: t('common.tryAgain'), icon: 'refresh', onclick: () => lookup(id) }));
    }
  }
  return {
    update(id, games) {
      if (id !== selected) {
        reset();
        if (!id) {
          // Restore focus after the shared shell focuses the route.
          queueMicrotask(() => opener?.focus({ preventScroll: true }));
          return;
        }
        selected = id;
        opener = [...root.querySelectorAll('.ticket')].find(a => a.getAttribute('href') === href('cash', id));
        render(body, button({ label: t('lobby.backToGames'), icon: 'back', onclick: back }), t('common.loading'));
        sheet.append(toasts);
        sheet.showModal();
      }
      if (!id) return;
      const listed = games?.find(item => item.id === id);
      if (listed) show(listed);
      else if (!requested && !detail) lookup(id);
    },
    destroy: reset,
  };
}

export function mountLobby(root, route) {
  const section = route.section;
  const cash = section === 'cash';
  const filter = choices[section];
  let selected = route.game, data, network = 'all';
  const mine = h('div', { class: 'mine-slot' });
  const stats = h('div', { class: 'totals' });
  const poster = h('header', { class: 'poster' },
    h('div', { class: 'poster-type' }, h('p', null, roomTagline()),
      h('h1', null, t(cash ? 'title.cashGames' : 'title.tournaments')), stats));
  const grid = h('div', { class: 'tickets' });
  const tools = h('div', { class: 'catalog-tools' });
  const networks = h('div', { class: 'network-strip' });
  const board = h('div', { class: 'catalog' }, poster, mine, tools, networks, grid);
  render(root, board);
  const sheet = seatSheet(root);

  function paintTools() {
    const search = searchField({
      placeholder: t('common.search'),
      label: t(cash ? 'lobby.searchCash' : 'lobby.searchTourneys'), value: filter.query,
      onInput(q) { filter.query = q; paint(); },
    });
    const sort = select(t('tournament.players') + ' / ' + t('tournament.buyIn'),
      [['players', t('tournament.players') + ' ↓'], ['price', t('tournament.buyIn') + ' ↑']],
      filter.sort, value => { filter.sort = value; paint(); });
    const type = select(t(cash ? 'lobby.tableSize' : 'lobby.status'),
      sections[section].map((name, index) => [index, t(name)]),
      filter.type, value => { filter.type = Number(value); paint(); });
    const mode = hasPlay() ? h('button', {
      type: 'button', class: 'practice', 'aria-pressed': String(playMoney()),
      onclick() {
        setPlayMoney(!playMoney());
        clear();
        tools.querySelector('.practice').focus();
      },
    }, h('i'), t('network.play')) : null;
    const view = iconButton({
      icon: compact ? 'grid' : 'list', label: t(compact ? 'lobby.viewGrid' : 'lobby.viewList'),
      class: 'view-switch', onclick() {
        compact = !compact;
        paintTools();
        paint();
        tools.querySelector('.view-switch').focus();
      },
    });
    render(tools, search, type, sort, mode, view);
  }
  function clear() {
    network = 'all';
    filter.query = '';
    filter.type = 0;
    paintTools();
    paint();
  }
  function paint() {
    grid.classList.toggle('compact', compact);
    if (!data) {
      render(grid, Array.from({ length: 8 }, tileSkeleton));
      return;
    }
    const items = (cash ? data.games : data.tournaments).filter(item => inMode(item.asset));
    const counts = new Map();
    const chain = item => networkOf(assetById(item.asset));
    for (const item of items) counts.set(chain(item), (counts.get(chain(item)) ?? 0) + 1);
    if (!counts.has(network)) network = 'all';
    const nets = [...counts.keys()].sort();
    const active = networks.querySelector('[aria-checked="true"]');
    const restore = networks.contains(document.activeElement);
    const left = active?.parentElement.scrollLeft;
    if (keyed(networks, JSON.stringify([network, ...counts]), () => nets.length < 2 ? null : chips({
      value: network, label: t('common.network'),
      items: [{ key: 'all', label: t('network.all'), count: items.length },
        ...nets.map(key => ({ key, chain: chainOfNetwork(allAssets(), key), label: networkName(key), count: counts.get(key) }))],
      onChange(key) { network = key; paint(); },
    }))) {
      const current = networks.querySelector('[aria-checked="true"]');
      if (current && left) current.parentElement.scrollLeft = left;
      if (restore) current?.focus({ preventScroll: true });
    }
    const price = item => cash ? item.min_buy_in : item.entry_fee + (item.fee ?? 0);
    const players = item => cash ? item.players : item.entrants;
    const visible = items.filter(item => {
      if (network !== 'all' && network !== chain(item)) return false;
      if (filter.type && group(item, cash) !== filter.type) return false;
      const name = cash ? `${item.preset ?? ''} ${item.small_blind}/${item.big_blind}` : item.name;
      return !filter.query || `${name} ${assetLabel(assetById(item.asset))}`.toLowerCase().includes(filter.query);
    });
    visible.sort((a, b) => (filter.sort === 'players' ? players(b) - players(a) : 0) || price(a) - price(b));
    const sum = fn => fmtInt(visible.reduce((total, item) => total + fn(item), 0));
    render(stats, stat(cash ? 'lobby.tablesLabel' : 'title.tournaments', cash ? sum(item => item.tables) : fmtInt(visible.length)),
      stat(cash ? 'lobby.playersNow' : 'tournament.registered', sum(players)),
      cash ? stat('lobby.openSeats', sum(item => item.free_seats)) : null);
    keyed(grid, JSON.stringify(visible), () => visible.length ? visible.map(item => ticket(item, cash)) :
      emptyState({ iconName: cash ? 'cash' : 'trophy', title: t(cash ? 'lobby.noGames' : 'lobby.noTourneys'),
        text: t(items.length ? 'lobby.noMatches' : cash ? 'lobby.noCashInMode' : 'lobby.noTournamentsInMode'),
        action: items.length ? button({ label: t('lobby.clearFilters'), icon: 'close', collapse: false, onclick: clear }) : null }));
  }
  function paintMine() { keyed(mine, JSON.stringify(account.value?.me?.games ?? null), mineStrip); }
  paintMine();
  paintTools();
  paint();
  const offAccount = account.changed.on(paintMine);
  const offFeed = lobbyFeed().use(value => {
    if (!value) return;
    data = value;
    paint();
    sheet.update(selected, data.games);
  });
  sheet.update(selected, data?.games);
  return {
    update(next) {
      if (next.section !== section) return false;
      selected = next.game;
      sheet.update(selected, data?.games);
      return true;
    },
    destroy() { offFeed(); offAccount(); sheet.destroy(); },
  };
}
