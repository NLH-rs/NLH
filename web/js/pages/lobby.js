import * as api from '../api.js';
import { h, keyed, link, render } from '../dom.js';
import { assetLabel, fmtInt, tokenAmount } from '../format.js';
import { live } from '../live.js';
import { session } from '../session.js';
import { refreshAccount, store } from '../store.js';
import { fail, notify } from '../toast.js';
import { badge, busy, emptyState, pageTitle } from '../views.js';

const buyIn = (table) => `${fmtInt(table.min_buy_in)}–${fmtInt(table.max_buy_in)}`;

// Quick-seat choices derived from the open tables: every preset, plus any
// table of an asset (optionally narrowed by big blind).
function quickSeatOptions(tables) {
  const presets = new Map();
  const blinds = new Map(); // "asset|bb" -> aggregate
  const merge = (map, key, init, table) => {
    const entry = map.get(key) ?? { ...init, min: Infinity, max: 0 };
    entry.min = Math.min(entry.min, table.min_buy_in);
    entry.max = Math.max(entry.max, table.max_buy_in);
    map.set(key, entry);
  };
  for (const table of tables) {
    if (table.lobby) merge(presets, table.lobby, { asset: table.asset }, table);
    merge(blinds, `${table.asset}|${table.big_blind}`, { asset: table.asset, bigBlind: table.big_blind }, table);
  }
  const options = [];
  for (const [name, p] of presets) options.push({ ...p, key: `preset|${name}`, label: `${name} (preset)`, body: { preset: name } });
  for (const [key, b] of blinds) {
    const asset = store.asset(b.asset);
    options.push({ ...b, key: `asset|${key}`, label: `${asset?.symbol ?? b.asset} any table, big blind ${fmtInt(b.bigBlind)}`, body: { asset: b.asset, big_blind: b.bigBlind } });
  }
  return options;
}

function quickSeat(tables) {
  const options = quickSeatOptions(tables);
  const section = h('section', { class: 'card-panel' }, h('h2', null, 'Quick seat'));
  if (options.length === 0) {
    section.append(emptyState('No tables are open.'));
    return section;
  }

  const select = h('select', { id: 'qs-select', name: 'choice' }, options.map((o) => h('option', { value: o.key }, o.label)));
  const amount = h('input', { id: 'qs-buyin', name: 'buy_in', type: 'number', step: 1, required: true, inputmode: 'numeric' });
  const hint = h('p', { class: 'muted', 'aria-live': 'polite' });
  const submit = h('button', { type: 'submit' }, 'Sit down');
  const current = () => options.find((o) => o.key === select.value);
  const sync = (reset) => {
    const o = current();
    amount.min = o.min;
    amount.max = o.max;
    if (reset || !amount.value) amount.value = o.min;
    const asset = store.asset(o.asset);
    const token = tokenAmount(Number(amount.value) || 0, asset);
    hint.textContent = `Buy-in ${fmtInt(o.min)}–${fmtInt(o.max)} chips${token === null ? '' : `, ${token} ${asset.symbol} now`}. You are seated at a random table with a free seat.`;
  };
  select.addEventListener('change', () => sync(true));
  amount.addEventListener('input', () => sync(false));
  sync(true);

  const form = h('form', { class: 'form' }, h('label', { for: 'qs-select' }, 'Game'), select, h('label', { for: 'qs-buyin' }, 'Buy-in (chips)'), amount, hint, submit);
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    if (!session.signedIn) return fail(new Error('Sign in to take a seat.'));
    await busy(submit, async () => {
      try {
        const view = await api.post('/v1/tables/seat', { ...current().body, buy_in: Number(amount.value) });
        refreshAccount().catch(() => {});
        location.hash = `#/table/${view.id}`;
      } catch (error) {
        if (error.code === 'already_seated') notify('You already sit at a matching table; open it from the list.');
        else fail(error);
      }
    });
  });
  section.append(form);
  return section;
}

function cashTable(tables) {
  const rows = tables.map((t) => {
    const asset = store.asset(t.asset);
    return h(
      'tr',
      null,
      h('th', { scope: 'row' }, t.name),
      h('td', null, assetLabel(asset) || t.asset),
      h('td', null, `${fmtInt(t.small_blind)}/${fmtInt(t.big_blind)}`),
      h('td', null, buyIn(t)),
      h('td', null, `${t.occupied}/${t.seats}`, t.hand_live ? h('span', { class: 'dot live', title: 'Hand in progress' }) : null),
      h('td', null, link(`#/table/${t.id}`, t.free > 0 ? 'Join' : 'Watch', { class: 'button small', 'aria-label': `${t.free > 0 ? 'Join' : 'Watch'} ${t.name}` })),
    );
  });
  return h(
    'section',
    { class: 'card-panel' },
    h('h2', null, 'Cash tables'),
    tables.length === 0
      ? emptyState('No cash tables are open.')
      : h(
          'div',
          { class: 'table-wrap' },
          h('table', null, h('thead', null, h('tr', null, ['Table', 'Asset', 'Blinds', 'Buy-in', 'Seats', ''].map((t) => h('th', { scope: 'col' }, t || h('span', { class: 'sr-only' }, 'Open'))))), h('tbody', null, rows)),
        ),
  );
}

const PHASE_KIND = { registering: 'good', running: '', finished: 'muted', cancelled: 'muted' };

function tournamentTable(tournaments) {
  const rows = tournaments.map((t) => {
    const asset = store.asset(t.asset);
    const verb = t.phase === 'registering' ? 'Register' : 'Open';
    const fee = t.fee > 0 ? `${fmtInt(t.entry_fee)}+${fmtInt(t.fee)}` : fmtInt(t.entry_fee);
    return h(
      'tr',
      null,
      h('th', { scope: 'row' }, t.name),
      h('td', null, assetLabel(asset) || t.asset),
      h('td', null, badge(t.phase, PHASE_KIND[t.phase])),
      h('td', null, fee),
      h('td', null, `${t.entrants}/${t.max_entrants}`),
      h('td', null, fmtInt(t.prize_pool)),
      h('td', null, link(`#/tournament/${t.id}`, verb, { class: 'button small', 'aria-label': `${verb} ${t.name}` })),
    );
  });
  return h(
    'section',
    { class: 'card-panel' },
    h('h2', null, 'Tournaments'),
    tournaments.length === 0
      ? emptyState('No tournaments yet.')
      : h(
          'div',
          { class: 'table-wrap' },
          h('table', null, h('thead', null, h('tr', null, ['Tournament', 'Asset', 'Status', 'Entry', 'Entrants', 'Prize pool', ''].map((t) => h('th', { scope: 'col' }, t || h('span', { class: 'sr-only' }, 'Open'))))), h('tbody', null, rows)),
        ),
  );
}

export function mountLobby(root) {
  const seat = h('div');
  const cash = h('div');
  const tournaments = h('div');
  root.append(pageTitle('Lobby', 'Cash tables and tournaments update live.'), h('div', { class: 'stack' }, seat, cash, tournaments));

  const off = live.subscribe('lobby', {
    onData(data) {
      const options = quickSeatOptions(data.tables);
      // Keep the quick-seat form (and what the user typed) unless the choices changed.
      keyed(seat, JSON.stringify(options.map((o) => [o.key, o.min, o.max])), () => quickSeat(data.tables));
      render(cash, cashTable(data.tables));
      render(tournaments, tournamentTable(data.tournaments));
    },
    poll: api.fetchLobby,
  });
  return { destroy: off };
}
