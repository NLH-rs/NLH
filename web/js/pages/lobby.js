// Lobby: cash games (tables grouped by stakes) and tournaments. Filters are
// chips (networks), a searchable token picker and a search box, and the
// lists are virtual, so thousands of games and tokens stay quick on a phone.

import * as api from '../api.js';
import { h, render } from '../dom.js';
import { assetLabel, assetSearch, fmtInt, networkOf, plural, tokenAmount } from '../format.js';
import { live } from '../live.js';
import { session } from '../session.js';
import { refreshAccount, store } from '../store.js';
import { fail, notify } from '../toast.js';
import { VirtualList, amountSheet, avatar, chipGroup, icon, pick, searchBox, sheet } from '../ui.js';
import { badge } from '../views.js';

// Filters survive navigation within the session.
const filters = { network: null, asset: null, query: '', phase: 'open' };

const PHASES = [
  { key: 'open', label: 'Open' },
  { key: 'registering', label: 'Registering' },
  { key: 'running', label: 'Running' },
  { key: 'all', label: 'All' },
];
const PHASE_KIND = { registering: 'good', running: 'accent' };

export function assetAvatar(asset, fallback = '?') {
  return avatar(asset?.symbol ?? fallback, asset?.id ?? fallback, asset?.chain ?? null);
}

function networks() {
  return [...new Set(store.assets.map(networkOf))];
}

function matchesAsset(assetId) {
  const asset = store.asset(assetId);
  if (filters.asset && assetId !== filters.asset) return false;
  if (filters.network && networkOf(asset) !== filters.network) return false;
  return true;
}

const stakes = (g) => `${fmtInt(g.small_blind)}/${fmtInt(g.big_blind)}`;

export function mountLobby(root, mode) {
  const cash = mode === 'cash';
  let data = null;

  const head = h('div', { class: 'page-head' });
  const summary = h('span');
  const list = new VirtualList({
    rowHeight: 68,
    empty: cash ? 'No cash games match these filters.' : 'No tournaments match these filters.',
    renderRow: cash ? gameRow : tournamentRow,
  });
  const panel = h('div', { class: 'list-panel' }, h('div', { class: 'list-head' }, summary), list.el);
  root.append(h('div', { class: 'page lobby' }, head, h('div', { class: 'page-body' }, panel)));

  function drawHead() {
    const asset = filters.asset ? store.asset(filters.asset) : null;
    const tokenButton = h(
      'button',
      { type: 'button', class: 'ghost', 'aria-haspopup': 'dialog', onclick: chooseToken },
      asset ? assetAvatar(asset) : null,
      h('span', { class: 'ellipsis' }, asset ? assetLabel(asset) : 'All tokens'),
      icon('chevron'),
    );
    render(
      head,
      h('h1', null, cash ? 'Cash games' : 'Tournaments'),
      h(
        'div',
        { class: 'filters' },
        chipGroup(
          [{ key: null, label: 'All networks' }, ...networks().map((n) => ({ key: n, label: n }))],
          filters.network,
          (key) => {
            filters.network = key;
            if (filters.asset && networkOf(store.asset(filters.asset)) !== key && key !== null) filters.asset = null;
            drawHead();
            drawList();
          },
          'Network',
        ),
        cash ? null : chipGroup(PHASES, filters.phase, (key) => {
          filters.phase = key;
          drawHead();
          drawList();
        }, 'Status'),
        h('div', { class: 'row nowrap' }, tokenButton, h('div', { class: 'grow' }, searchBox(cash ? 'Stakes or name, e.g. 10/20' : 'Tournament name', (q) => {
          filters.query = q;
          drawList();
        }, filters.query))),
      ),
    );
  }

  async function chooseToken() {
    const assets = store.assets.filter((a) => !filters.network || networkOf(a) === filters.network);
    const items = [
      { key: '*', title: 'All tokens', sub: filters.network ?? 'Every network', search: 'all tokens', lead: avatar('*', 'all') },
      ...assets.map((a) => ({ key: a.id, title: assetLabel(a), sub: a.id, lead: assetAvatar(a), search: assetSearch(a) })),
    ];
    const key = await pick('Token', items, { selected: filters.asset ?? '*', placeholder: 'Search tokens' });
    if (key === undefined) return;
    filters.asset = key === '*' ? null : key;
    drawHead();
    drawList();
  }

  function drawList() {
    if (!data) return;
    const q = filters.query;
    if (cash) {
      const games = data.games.filter((g) => matchesAsset(g.asset) && (!q || `${stakes(g)} ${g.preset ?? ''} ${g.asset} ${g.small_blind}/${g.big_blind}`.toLowerCase().includes(q)));
      const players = games.reduce((n, g) => n + g.players, 0);
      const tables = games.reduce((n, g) => n + g.tables, 0);
      summary.textContent = `${plural(games.length, 'game')} · ${plural(tables, 'table')} · ${fmtInt(players)} playing`;
      list.set(games);
    } else {
      const phase = (t) => (filters.phase === 'all' ? true : filters.phase === 'open' ? t.phase === 'registering' || t.phase === 'running' : t.phase === filters.phase);
      const tours = data.tournaments.filter((t) => matchesAsset(t.asset) && phase(t) && (!q || t.name.toLowerCase().includes(q)));
      summary.textContent = plural(tours.length, 'tournament');
      list.set(tours);
    }
  }

  function gameRow(g) {
    const asset = store.asset(g.asset);
    const meter = h('span', { class: 'seats-meter', 'aria-hidden': 'true' });
    const filled = g.tables ? Math.round((g.players / (g.tables * g.seats)) * g.seats) : 0;
    for (let i = 0; i < g.seats; i += 1) meter.append(h('i', { class: i < filled ? 'on' : '' }));
    return h(
      'button',
      { type: 'button', class: 'list-row', onclick: () => openGame(g), 'aria-label': `${stakes(g)} ${assetLabel(asset)}, ${g.seats}-max, ${g.players} playing` },
      assetAvatar(asset, g.asset),
      h(
        'span',
        { class: 'main' },
        h('span', { class: 'title' }, h('span', { class: 'stakes' }, stakes(g)), ` · ${asset?.symbol ?? g.asset} · ${g.seats === 2 ? 'Heads-up' : `${g.seats}-max`}`),
        h('span', { class: 'sub' }, `${networkOf(asset)} · buy-in ${fmtInt(g.min_buy_in)}–${fmtInt(g.max_buy_in)}${g.preset ? ` · ${g.preset}` : ''}`),
      ),
      h('span', { class: 'side' }, h('strong', { class: 'num' }, `${fmtInt(g.players)} playing`), h('span', { class: 'muted num' }, plural(g.tables, 'table')), meter),
    );
  }

  function tournamentRow(t) {
    const asset = store.asset(t.asset);
    const entry = t.fee > 0 ? `${fmtInt(t.entry_fee)}+${fmtInt(t.fee)}` : fmtInt(t.entry_fee);
    return h(
      'a',
      { class: 'list-row', href: `#/tournament/${t.id}` },
      assetAvatar(asset, t.asset),
      h('span', { class: 'main' }, h('span', { class: 'title' }, t.name), h('span', { class: 'sub' }, `${assetLabel(asset)} · entry ${entry} · ${t.entrants}/${t.max_entrants} players`)),
      h('span', { class: 'side' }, badge(t.phase, PHASE_KIND[t.phase] ?? ''), h('strong', { class: 'num' }, `Pool ${fmtInt(t.prize_pool)}`)),
    );
  }

  // A game: play now (random table with a free seat) or pick a table.
  function openGame(g) {
    const asset = store.asset(g.asset);
    sheet(
      `${stakes(g)} ${asset?.symbol ?? g.asset}`,
      (close) => {
        const tables = h('div', { class: 'stack' }, h('p', { class: 'muted' }, 'Loading tables…'));
        api
          .get(`/v1/tables?asset=${encodeURIComponent(g.asset)}&limit=200`)
          .then((all) => {
            const same = all.filter((t) => t.big_blind === g.big_blind && t.small_blind === g.small_blind && t.seats === g.seats && (t.lobby ?? null) === (g.preset ?? null));
            render(
              tables,
              same.length === 0
                ? h('p', { class: 'muted' }, 'No table is open right now; Play now opens one.')
                : same.map((t) =>
                    h(
                      'a',
                      { class: 'list-row panel', href: `#/table/${t.id}`, onclick: () => close() },
                      h('span', { class: 'main' }, h('span', { class: 'title' }, t.name), h('span', { class: 'sub' }, `${t.occupied}/${t.seats} seated${t.hand_live ? ' · hand in progress' : ''}`)),
                      h('span', { class: 'badge' }, t.free > 0 ? 'Join' : 'Watch'),
                    ),
                  ),
            );
          })
          .catch((error) => render(tables, h('p', { class: 'muted' }, error.message)));
        return {
          body: [
            h(
              'dl',
              { class: 'facts' },
              fact('Token', assetLabel(asset)),
              fact('Blinds', stakes(g)),
              fact('Table size', `${g.seats} seats`),
              fact('Buy-in', `${fmtInt(g.min_buy_in)}–${fmtInt(g.max_buy_in)}`),
              fact('Playing', `${fmtInt(g.players)} at ${plural(g.tables, 'table')}`),
              fact('Your balance', session.signedIn ? fmtInt(store.balance(g.asset)) : '—'),
            ),
            h('h3', null, 'Tables'),
            tables,
          ],
          foot: [h('button', { type: 'button', onclick: () => close('play') }, 'Play now')],
        };
      },
    ).then((choice) => choice === 'play' && playNow(g));
  }

  async function playNow(g) {
    if (!session.signedIn) {
      notify('Create an account or sign in to play.');
      location.hash = '#/account';
      return;
    }
    const asset = store.asset(g.asset);
    const balance = store.balance(g.asset);
    if (balance < g.min_buy_in) {
      notify(`You need at least ${fmtInt(g.min_buy_in)} ${asset?.symbol ?? ''} chips; deposit in the wallet.`);
      return;
    }
    const max = Math.min(g.max_buy_in, balance);
    const buyIn = await amountSheet({
      title: 'Buy-in',
      min: g.min_buy_in,
      max,
      initial: Math.min(max, g.big_blind * 100),
      presets: [
        { label: 'Min', value: g.min_buy_in },
        { label: '100 BB', value: g.big_blind * 100 },
        { label: 'Max', value: max },
      ],
      describe: (n) => {
        const token = tokenAmount(n, asset);
        return { big: `${fmtInt(n)} chips`, detail: `${token === null ? '' : `${token} ${asset.symbol} · `}${fmtInt(n / g.big_blind)} big blinds · balance ${fmtInt(balance)}` };
      },
      confirm: (n) => `Sit down with ${fmtInt(n)}`,
    });
    if (buyIn === undefined) return;
    const body = g.preset ? { preset: g.preset, buy_in: buyIn } : { asset: g.asset, big_blind: g.big_blind, buy_in: buyIn };
    try {
      const view = await api.post('/v1/tables/seat', body);
      refreshAccount().catch(() => {});
      location.hash = `#/table/${view.id}`;
    } catch (error) {
      if (error.code === 'already_seated') notify('You already sit at a matching table with room. Open it from the game’s tables.');
      else fail(error);
    }
  }

  drawHead();
  const off = live.subscribe('lobby', {
    onData(next) {
      data = next;
      drawList();
    },
    poll: api.fetchLobby,
  });
  return {
    destroy() {
      off();
      list.destroy();
    },
  };
}

function fact(label, value) {
  return h('div', null, h('dt', null, label), h('dd', null, value));
}
