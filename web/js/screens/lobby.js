import { filterCatalog, prizePool, ticketList } from '../core/catalog.js';
import { fetchGame } from '../core/api.js';
import { h, keyed, ltr, render } from '../core/dom.js';
import { assetLabel, fmtInt, fmtNumber, isOnchain, money, networkLabel, networkName, networkOf, tokenAmount, tokenAmountPlain } from '../core/format.js';
import { t } from '../core/i18n.js';
import { setMeta } from '../core/meta.js';
import { hasPlay, inMode, modeChanged, playMoney, setPlayMoney } from '../core/mode.js';
import { go, href } from '../core/router.js';
import { account, allAssets, assetById, assetsChanged, loadAssets, lobbyFeed } from '../core/store.js';
import { roomTagline } from '../ui/brand.js';
import { button, iconButton } from '../ui/button.js';
import { chainOfNetwork } from '../ui/chains.js';
import { siteFooter } from '../ui/footer.js';
import { chips, emptyState, phasePill, searchField, sk, skeleton, tokenMark, totalsSkeleton } from '../ui/components.js';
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

function formatPicker(section, filter, paint) {
  const cash = section === 'cash';
  const icons = cash ? ['size_any', 'size_hu', 'size_36', 'size_full'] : ['layers', 'user_plus', 'play', 'trophy'];
  const labels = cash ? ['', fmtInt(2), `${fmtInt(3)}–${fmtInt(6)}`, `${fmtInt(7)}+`] : [];
  return h('div', { class: 'format-picker', role: 'radiogroup', 'aria-label': t(cash ? 'lobby.tableSize' : 'lobby.status') },
    sections[section].map((name, index) => h('label', null,
      h('input', {
        type: 'radio', name: 'catalog-format', value: index, 'data-tip': t(name), 'aria-label': t(name), checked: filter.type === index,
        onchange() { filter.type = index; paint(); },
      }),
      icon(icons[index]), labels[index] ? h('b', { 'aria-hidden': 'true', dir: 'ltr' }, labels[index]) : null)));
}

function sortPicker(filter, paint) {
  const players = t('tournament.players'), buyIn = t('tournament.buyIn');
  function choice(value, name, label) {
    return h('label', null,
      h('input', {
        type: 'radio', name: 'catalog-sort', value, checked: filter.sort === value,
        'aria-label': label, 'data-tip': label,
        onchange() { filter.sort = value; paint(); },
      }), icon(name), icon(value === 'players' ? 'down_arrow' : 'up_arrow'));
  }
  return h('div', { class: 'format-picker sort-picker', role: 'radiogroup', 'aria-label': `${players} / ${buyIn}` },
    choice('players', 'users', `${players} ↓`), choice('price', 'cash', `${buyIn} ↑`));
}

// The asset in the ticket header supplies the unit for both figures.
const stat = (name, value) => h('span', { class: 'metric' },
  h('small', null, t(name)), h('b', null, value));
const format = n => n === 2 ? t('lobby.headsUp') : t('lobby.seatsMax', { seats: n });
const amount = (value, asset) => tokenAmount(value, asset) ?? fmtInt(value);

function stake(name, asset, values, separator = '', breakdown = '') {
  const text = values.map(value => amount(value, asset)).join(separator);
  let estimate;
  if (isOnchain(asset) && Number.isFinite(asset.usd_price) && asset.usd_price > 0) {
    const dollars = values.map(value => Number(tokenAmountPlain(value, asset)) * asset.usd_price);
    if (dollars.every(Number.isFinite)) {
      estimate = '≈ ' + dollars.map(value => fmtNumber(value, {
        style: 'currency', currency: 'USD', ...(value > 0 && value < .01 ? { maximumSignificantDigits: 2 } : {}),
      })).join(separator);
    }
  }
  const metric = stat(name, ltr(text));
  const detail = [breakdown, estimate].filter(Boolean).join(' · ');
  if (detail) {
    metric.dataset.tip = detail;
    metric.append(h('span', { class: 'sr-only' }, detail));
  }
  return metric;
}

function tournamentBuyIn({ entry_fee, fee = 0 }, asset) {
  const breakdown = fee ? t('tournament.feeBreakdown', {
    entry: money(entry_fee, asset, { mode: 'coin' }), fee: money(fee, asset, { mode: 'coin' }),
  }) : '';
  return stake('tournament.buyIn', asset, [BigInt(entry_fee) + BigInt(fee)], '', breakdown);
}

function ticket(item, cash) {
  const asset = assetById(item.asset);
  const target = href(cash ? 'cash' : 'tournament', item.id);
  const custom = !cash && !item.lobby;
  const name = custom ? item.name : asset.symbol;
  const counts = cash ? [item.players, item.seats * item.tables] : item.phase === 'running' ?
    [item.alive, item.entrants] : [item.entrants, item.max_entrants];
  const players = counts.map(n => fmtInt(n)).join(' / ');
  const availability = cash ? `${t('lobby.openSeats')}: ${fmtInt(item.free_seats)}` : '';
  const occupancy = h('span', { class: 'occupancy', 'data-tip': availability || null }, icon('users'),
    h('span', { class: 'sr-only' }, t('tournament.players')), ltr(players),
    cash ? h('span', { class: 'sr-only' }, availability) : null);
  return h('a', { class: 'ticket', href: target, 'aria-haspopup': cash ? 'dialog' : null },
    h('span', { class: 'ticket-head' }, tokenMark(asset),
      h('span', { class: 'asset-copy' },
        h('strong', { title: cash ? name : item.name }, name),
        h('small', null, custom ? assetLabel(asset) : networkLabel(asset))),
      h('span', { class: 'ticket-status' },
        cash ? h('span', { class: 'format', 'data-size': group(item, true) }, format(item.seats)) : phasePill(item.phase),
        occupancy)),
    cash ? stake('tournament.blinds', asset, [item.small_blind, item.big_blind], ' / ') : tournamentBuyIn(item, asset),
    cash ? stake('tournament.buyIn', asset, [item.min_buy_in, item.max_buy_in], ' – ') :
      stake('tournament.prizePool', asset, [prizePool(item)]));
}

export function tileSkeleton() {
  const value = () => h('span', { class: 'metric' }, h('small', null, sk('line')), h('b', null, sk('line', 'w-80')));
  return h('div', { class: 'ticket placeholder', 'aria-hidden': 'true' },
    h('span', { class: 'ticket-head' }, sk('circle'),
      h('span', { class: 'asset-copy' }, h('strong', null, sk('line', 'w-60')), h('small', null, sk('line', 'w-80'))),
      h('span', { class: 'ticket-status' }, sk('pill'), h('span', { class: 'occupancy' }, sk('line')))), value(), value());
}

function seatSkeleton(back) {
  return h('div', { class: 'detail' },
    h('header', { class: 'detail-head' }, iconButton({ label: t('lobby.backToGames'), icon: 'back', onclick: back }),
      sk('circle', 'lg'), h('div', { class: 'sk-stack' }, sk('line', 'lg'), sk('line', 'w-70')), sk('circle')),
    skeleton(t('common.loading'), [
      h('div', { class: 'facts' }, Array.from({ length: 2 }, () =>
        h('div', { class: 'fact sk-stack' }, sk('line', 'w-50'), sk('line', 'lg w-70')))),
      sk('line', 'lg w-40'), sk('btn'), sk('btn', 'lg'), sk('btn'),
    ]));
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
  // Native dialogs retarget backdrop events to the dialog itself. Exclude
  // padding, scrollbars, and drags that started inside a form or slider.
  function outside(event) {
    if (event.target !== sheet) return false;
    const { left, right, top, bottom } = sheet.getBoundingClientRect();
    return event.clientX < left || event.clientX > right || event.clientY < top || event.clientY > bottom;
  }
  let pressedOutside = false;
  sheet.addEventListener('pointerdown', event => { pressedOutside = event.button === 0 && outside(event); });
  sheet.addEventListener('click', event => {
    if (pressedOutside && outside(event)) back();
    pressedOutside = false;
  });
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
    const asset = assetById(game.asset);
    const small = amount(game.small_blind, asset);
    const big = money(game.big_blind, asset, { mode: 'coin' });
    setMeta({
      title: game.preset ?? `${small}/${big}`,
      path: href('cash', game.id),
      description: t('lobby.description', { game: game.preset ?? game.asset, format: format(game.seats),
        small, big, count: game.players }),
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
          queueMicrotask(() => [...root.querySelectorAll('.ticket')].find(a => a.getAttribute('href') === opener)?.focus({ preventScroll: true }));
          return;
        }
        selected = id;
        opener = href('cash', id);
        render(body, seatSkeleton(back));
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
  const modeTag = h('span', { class: 'mode-tag', hidden: true });
  const poster = h('header', { class: `poster poster-${section}` },
    h('div', { class: 'poster-type' }, h('p', null, roomTagline(), modeTag),
      h('h1', null, t(cash ? 'title.cashGames' : 'title.tournaments')), stats));
  const grid = h('div', { class: 'tickets' });
  const reconcile = ticketList(grid, item => ticket(item, cash));
  const tools = h('div', { class: 'catalog-tools' });
  const networks = h('div', { class: 'network-strip' });
  const board = h('div', { class: 'catalog' }, poster, mine, tools, networks, grid, siteFooter());
  render(root, board);
  const sheet = seatSheet(root);

  function paintTools() {
    const search = searchField({
      placeholder: t('common.search'),
      label: t(cash ? 'lobby.searchCash' : 'lobby.searchTourneys'), value: filter.query,
      onInput(q) { filter.query = q; paint(); },
    });
    const sort = sortPicker(filter, paint);
    const type = formatPicker(section, filter, paint);
    const mode = hasPlay() ? h('button', {
      type: 'button', class: 'practice', 'aria-pressed': String(playMoney()),
      // The change is announced by `modeChanged`; nothing is rebuilt here, so focus stays put.
      onclick() { setPlayMoney(!playMoney()); },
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
    grid.setAttribute('aria-busy', String(!data));
    if (!data) {
      render(stats, totalsSkeleton(cash ? 3 : 2));
      render(networks, playMoney() ? null : h('div', { class: 'sk-row' }, Array.from({ length: 5 }, () => sk('pill'))));
      render(grid, Array.from({ length: 8 }, tileSkeleton));
      return;
    }
    const items = (cash ? data.games : data.tournaments).filter(item => inMode(item.asset));
    const chain = item => networkOf(assetById(item.asset));
    const searchText = item => {
      const asset = assetById(item.asset);
      const name = cash ? `${item.preset ?? ''} ${amount(item.small_blind, asset)}/${amount(item.big_blind, asset)}` : item.name;
      return `${name} ${assetLabel(asset)}`;
    };
    const facetOptions = {
      category: item => group(item, cash),
      selectedCategory: filter.type,
      query: filter.query,
      searchText,
      network: chain,
    };
    let catalog = filterCatalog(items, { ...facetOptions, selectedNetwork: network });
    if (!catalog.counts.has(network)) {
      network = 'all';
      catalog = filterCatalog(items, { ...facetOptions, selectedNetwork: network });
    }
    const { items: visible, counts, total } = catalog;
    const nets = [...counts.keys()].sort();
    const active = networks.querySelector('[aria-checked="true"]');
    const restore = networks.contains(document.activeElement);
    const left = active?.parentElement.scrollLeft;
    if (keyed(networks, JSON.stringify([network, ...counts]), () => nets.length < 2 ? null : chips({
      value: network, label: t('common.network'), className: 'chips-icons-narrow',
      items: [{ key: 'all', label: t('network.all'), count: total },
        ...nets.map(key => ({ key, chain: chainOfNetwork(allAssets(), key), label: networkName(key), count: counts.get(key) }))],
      onChange(key) { network = key; paint(); },
    }))) {
      const current = networks.querySelector('[aria-checked="true"]');
      if (current && left) current.parentElement.scrollLeft = left;
      if (restore) current?.focus({ preventScroll: true });
    }
    const quoted = items.every(item => assetById(item.asset)?.usd_price > 0);
    const price = item => {
      const value = cash ? item.min_buy_in : item.entry_fee + (item.fee ?? 0);
      const asset = assetById(item.asset);
      return Number(tokenAmountPlain(value, asset) ?? value) * (quoted ? asset.usd_price : 1);
    };
    const players = item => cash ? item.players : item.entrants;
    visible.sort((a, b) => (filter.sort === 'players' ? players(b) - players(a) : 0) || price(a) - price(b));
    const sum = fn => fmtInt(visible.reduce((total, item) => total + fn(item), 0));
    const totals = [cash ? sum(item => item.tables) : fmtInt(visible.length), sum(players), cash ? sum(item => item.free_seats) : null];
    keyed(stats, JSON.stringify(totals), () => [stat(cash ? 'lobby.tablesLabel' : 'title.tournaments', totals[0]),
      stat(cash ? 'lobby.playersNow' : 'tournament.registered', totals[1]), cash ? stat('lobby.openSeats', totals[2]) : null]);
    reconcile(visible, ({ revision, ...item }) => JSON.stringify([item, assetById(item.asset)]));
    if (visible.length) delete grid.dataset.key;
    else keyed(grid, String(Boolean(items.length)), () =>
      emptyState({ iconName: cash ? 'cash' : 'trophy', title: t(cash ? 'lobby.noGames' : 'lobby.noTourneys'),
        text: t(items.length ? 'lobby.noMatches' : cash ? 'lobby.noCashInMode' : 'lobby.noTournamentsInMode'),
        action: items.length ? button({ label: t('lobby.clearFilters'), icon: 'close', collapse: false, onclick: clear }) : null }));
  }
  function paintMine() { keyed(mine, JSON.stringify([playMoney(), account.value?.me?.games ?? null]), mineStrip); }
  // Restarts the short crossfade that hides the swap of one mode's rows for the other's.
  function fade(el) {
    el.classList.remove('swap');
    void el.offsetWidth;
    el.classList.add('swap');
  }
  const modeStatus = h('p', { class: 'sr-only', role: 'status' });
  board.append(modeStatus);
  function paintMode() {
    const play = playMoney();
    poster.dataset.mode = play ? 'play' : 'real';
    modeTag.hidden = !play;
    modeTag.textContent = play ? t('network.play') : '';
    tools.querySelector('.practice')?.setAttribute('aria-pressed', String(play));
  }
  let hadPlay = hasPlay();
  // The visitor switched mode: show the other mode's games from the cached
  // catalog at once, keep its running games listed, and refetch quietly.
  function switchMode() {
    network = 'all';
    paintMode();
    paintMine();
    fade(grid);
    paint();
    modeStatus.textContent = t(playMoney() ? 'lobby.mode.play' : 'lobby.mode.real');
    lobbyFeed().refresh()?.catch?.(() => {});
    if (!playMoney()) loadAssets().catch(() => {});
  }
  paintMine();
  paintTools();
  paintMode();
  paint();
  const offAccount = account.changed.on(paintMine);
  const offMode = modeChanged.on(switchMode);
  const offAssets = assetsChanged.on(() => {
    // The play currency may appear (or go) after the first paint: the toggle follows.
    if (hasPlay() !== hadPlay) { hadPlay = hasPlay(); paintTools(); paintMode(); }
    paintMine();
    paint();
  });
  // Missing quotes can also mean the oracle is still warming up.
  let refreshing = false;
  const refresh = setInterval(async () => {
    if (refreshing || document.hidden || playMoney() || !allAssets().some(isOnchain)) return;
    refreshing = true;
    try { await loadAssets(); }
    catch { /* Keep the current catalog; retry on the next tick. */ }
    finally { refreshing = false; }
  }, 60_000);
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
      // The shell resets #screen on navigation. Opening or closing a seat
      // sheet should leave the underlying catalog at the selected ticket.
      if (next.game !== selected) {
        const screen = root.closest('#screen');
        const top = screen.scrollTop;
        queueMicrotask(() => { if (root.isConnected) screen.scrollTop = top; });
      }
      selected = next.game;
      sheet.update(selected, data?.games);
      return true;
    },
    destroy() { clearInterval(refresh); offFeed(); offAccount(); offAssets(); offMode(); sheet.destroy(); },
  };
}
