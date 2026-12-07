// Table screen shared by cash tables and tournament tables.

import * as api from '../api.js';
import { cardEl, emptyCard } from '../cards.js';
import { h, keyed, link, render } from '../dom.js';
import { assetLabel, fmtInt, tokenAmount } from '../format.js';
import { live } from '../live.js';
import { session } from '../session.js';
import { refreshAccount, store } from '../store.js';
import { fail } from '../toast.js';
import { badge } from '../views.js';

const SPOTS = 9; // seat positions around the felt (CSS: .spot-0 is bottom centre)

export function mountCashTable(root, id) {
  return mountScreen(root, {
    id,
    cash: true,
    topic: `table:${id}`,
    fetch: () => api.fetchTable(id),
    act: (body) => api.post(`/v1/tables/${id}/actions`, body),
    back: { href: '#/lobby', label: 'Lobby' },
  });
}

export function mountTournamentTable(root, tournamentId, number) {
  return mountScreen(root, {
    cash: false,
    topic: `tournament:${tournamentId}:table:${number}`,
    fetch: () => api.fetchTournamentTable(tournamentId, number),
    act: (body) => api.post(`/v1/tournaments/${tournamentId}/tables/${number}/actions`, body),
    back: { href: `#/tournament/${tournamentId}`, label: 'Tournament' },
    title: `Table ${number}`,
  });
}

function mountScreen(root, cfg) {
  let detail = null;
  let pending = false;

  const head = h('header', { class: 'table-head' });
  const felt = h('div', { class: 'felt', role: 'group', 'aria-label': 'Poker table' });
  const status = h('p', { class: 'table-status', 'aria-live': 'polite' });
  const actions = h('div', { class: 'actions-slot' });
  const seatPanel = h('div', { class: 'seat-slot' });
  const result = h('div', { class: 'result-slot' });
  root.append(h('div', { class: 'table-screen' }, head, felt, status, actions, seatPanel, result));

  const nameOf = (player) => detail.names[player] ?? 'Player';
  const seatName = (seat) => {
    const entry = detail.table.seats[seat];
    return entry ? nameOf(entry.player) : `Seat ${seat + 1}`;
  };
  const isLive = (t) => Boolean(t.hand && !t.hand.finished);
  const asset = () => store.asset(detail.asset);

  // ----- data flow -----------------------------------------------------

  function apply(next) {
    detail = next;
    draw();
  }

  async function refetch() {
    try {
      apply(await cfg.fetch());
    } catch (error) {
      if (error.status === 404) return gone();
      fail(error);
    }
  }

  function gone() {
    fail(new Error('This table no longer exists.'));
    location.hash = cfg.back.href;
  }

  async function send(task) {
    if (pending) return;
    pending = true;
    draw();
    try {
      const response = await task();
      if (cfg.cash && response?.table) apply(response);
      else await refetch();
      refreshAccount().catch(() => {});
    } catch (error) {
      if (error.code !== 'stale_revision') fail(error);
      await refetch();
    } finally {
      pending = false;
      draw();
    }
  }

  const act = (action) => send(() => cfg.act({ revision: detail.revision, action }));

  // ----- drawing ---------------------------------------------------------

  function draw() {
    if (!detail) return;
    drawHead();
    drawFelt();
    drawActions();
    drawSeatPanel();
    drawResult();
    tick();
  }

  function drawHead() {
    const t = detail.table;
    const hand = t.hand;
    const a = asset();
    const blinds = cfg.cash ? t.config : hand;
    const parts = [];
    if (cfg.cash && a) parts.push(assetLabel(a));
    if (blinds) parts.push(`Blinds ${fmtInt(blinds.small_blind)}/${fmtInt(blinds.big_blind)}`);
    if (cfg.cash) parts.push(`Buy-in ${fmtInt(t.config.min_buy_in)}–${fmtInt(t.config.max_buy_in)}`);
    parts.push(`Hand #${t.hand_number}`);
    render(
      head,
      link(cfg.back.href, `← ${cfg.back.label}`, { class: 'back' }),
      h('h1', null, cfg.title ?? detail.name),
      h('p', { class: 'muted' }, parts.join(' · ')),
    );
  }

  function drawFelt() {
    const t = detail.table;
    const hand = t.hand;
    const count = t.seats.length;
    const origin = t.you ?? 0;
    const byseat = new Map((hand?.players ?? []).map((p) => [p.seat, p]));
    const live_ = isLive(t);

    const seats = t.seats.map((seat, i) => {
      const spot = Math.round((((i - origin + count) % count) * SPOTS) / count) % SPOTS;
      if (!seat && !cfg.cash) return null;
      if (!seat) return h('div', { class: `seat empty spot-${spot}` }, h('span', { class: 'seat-name' }, `Seat ${i + 1}`));
      const p = byseat.get(i);
      const inHand = Boolean(p?.occupied) && seat.in_hand;
      const stack = live_ && inHand ? p.stack : seat.stack;
      const won = hand?.finished ? (hand.payouts[i] ?? 0) : 0;
      const turn = live_ && hand.actor === i;
      const classes = ['seat', `spot-${spot}`];
      if (i === t.you) classes.push('you');
      if (turn) classes.push('turn');
      if (inHand && p.folded) classes.push('folded');
      if (won > 0) classes.push('winner');

      let cards = [];
      if (p?.hole_cards) cards = p.hole_cards.map((c) => cardEl(c));
      else if (live_ && inHand && !p.folded) cards = [cardEl(null), cardEl(null)];

      return h(
        'div',
        { class: classes.join(' ') },
        h('div', { class: 'seat-cards' }, cards),
        h(
          'div',
          { class: 'seat-info' },
          h('span', { class: 'seat-name' }, t.button === i ? h('span', { class: 'dealer', title: 'Dealer button' }, 'D') : null, nameOf(seat.player), i === t.you ? ' (you)' : ''),
          h('span', { class: 'seat-stack' }, fmtInt(stack)),
          inHand && p.all_in ? badge('all-in', 'bad') : null,
          seat.leaving ? badge('leaving') : null,
          live_ && inHand && p.street_bet > 0 ? h('span', { class: 'seat-bet' }, `bet ${fmtInt(p.street_bet)}`) : null,
          won > 0 ? h('span', { class: 'seat-won' }, `+${fmtInt(won)}`) : null,
          turn ? h('span', { class: 'turn-clock', 'aria-hidden': 'true' }, h('progress', { class: 'turn-timer', max: 1, value: 1 }), h('span', { class: 'turn-secs' })) : null,
        ),
      );
    });

    const board = [];
    for (let i = 0; i < 5; i += 1) board.push(hand && hand.board[i] !== undefined ? cardEl(hand.board[i]) : emptyCard());
    const pot = live_ ? h('p', { class: 'pot' }, 'Pot ', h('strong', null, fmtInt(hand.pot))) : null;
    render(felt, seats, h('div', { class: 'felt-center' }, h('div', { class: 'board' }, board), pot));

    status.textContent = statusText(t);
  }

  function statusText(t) {
    const hand = t.hand;
    if (isLive(t)) {
      if (hand.actor === null) return 'Dealing…';
      return hand.actor === t.you ? 'Your turn.' : `Waiting for ${seatName(hand.actor)}.`;
    }
    if (t.seats.filter(Boolean).length < 2) return 'Waiting for more players.';
    return hand?.finished ? 'Hand finished. The next hand starts shortly.' : 'The next hand starts shortly.';
  }

  function drawActions() {
    const t = detail.table;
    const hand = t.hand;
    const mine = isLive(t) && t.you !== null && hand.actor === t.you && hand.legal;
    const key = mine ? `${t.hand_number}|${hand.street}|${JSON.stringify(hand.legal)}|${hand.pot}` : 'idle';
    keyed(actions, key, () => (mine ? actionPanel(hand) : ''));
    const fieldset = actions.querySelector('fieldset');
    if (fieldset) fieldset.disabled = pending;
  }

  function actionPanel(hand) {
    const legal = hand.legal;
    const buttons = [];
    if (legal.can_fold) buttons.push(h('button', { type: 'button', class: 'danger', onclick: () => act({ type: 'fold' }) }, 'Fold'));
    if (legal.can_check) buttons.push(h('button', { type: 'button', class: 'secondary', onclick: () => act({ type: 'check' }) }, 'Check'));
    if (legal.can_call) buttons.push(h('button', { type: 'button', onclick: () => act({ type: 'call' }) }, `Call ${fmtInt(legal.to_call)}`));
    if (legal.all_in_to !== null) buttons.push(h('button', { type: 'button', class: 'secondary', onclick: () => act({ type: 'all_in' }) }, `All-in ${fmtInt(legal.all_in_to)}`));

    const fieldset = h('fieldset', { class: 'actions' }, h('legend', null, 'Your action'), h('div', { class: 'row' }, buttons));
    if (legal.min_raise_to !== null && legal.max_raise_to !== null) fieldset.append(raiseControls(hand));
    return fieldset;
  }

  function raiseControls(hand) {
    const { min_raise_to: min, max_raise_to: max, to_call: toCall } = hand.legal;
    const opening = hand.current_bet === 0;
    const verb = opening ? 'Bet' : 'Raise to';
    const clamp = (n) => Math.min(max, Math.max(min, Math.round(n)));
    const potAfterCall = hand.pot + toCall;

    const number = h('input', { id: 'raise-to', type: 'number', min, max, step: 1, value: min, inputmode: 'numeric', 'aria-label': 'Raise to' });
    const slider = h('input', { type: 'range', min, max, step: 1, value: min, 'aria-label': 'Raise amount' });
    const go = h('button', { type: 'button' });
    const set = (n) => {
      const value = clamp(n);
      number.value = value;
      slider.value = value;
      go.textContent = `${verb} ${fmtInt(value)}`;
    };
    set(min);
    slider.addEventListener('input', () => set(Number(slider.value)));
    number.addEventListener('input', () => {
      const typed = Number(number.value);
      if (Number.isFinite(typed)) {
        slider.value = clamp(typed);
        go.textContent = `${verb} ${fmtInt(clamp(typed))}`;
      }
    });
    number.addEventListener('change', () => set(Number(number.value)));
    go.addEventListener('click', () => act({ type: 'raise', to: clamp(Number(number.value)) }));

    const preset = (label, to) => h('button', { type: 'button', class: 'secondary small', onclick: () => set(to) }, label);
    return h(
      'div',
      { class: 'raise' },
      h('div', { class: 'row' }, slider, number),
      h('div', { class: 'row' }, preset('Min', min), preset('½ pot', hand.current_bet + potAfterCall / 2), preset('Pot', hand.current_bet + potAfterCall), preset('Max', max), go),
    );
  }

  function drawSeatPanel() {
    if (!cfg.cash) {
      keyed(seatPanel, 'none', () => '');
      return;
    }
    const t = detail.table;
    const free = t.seats.flatMap((s, i) => (s ? [] : [i]));
    const key = [session.signedIn, t.you, t.config.min_buy_in, t.config.max_buy_in, free.join(',')].join('|');
    keyed(seatPanel, key, () => {
      if (!session.signedIn) return h('section', { class: 'card-panel' }, h('p', null, link('#/account', 'Sign in'), ' to take a seat. You are watching as a spectator.'));
      return t.you === null ? joinForm(free) : seatedPanel();
    });
    const fieldsets = seatPanel.querySelectorAll('fieldset');
    for (const f of fieldsets) f.disabled = pending;
  }

  function hintFor(n) {
    const a = asset();
    const token = tokenAmount(n, a);
    return token === null ? '' : `${token} ${a.symbol}`;
  }

  function joinForm(free) {
    const { min_buy_in: min, max_buy_in: max } = detail.table.config;
    const amount = h('input', { id: 'join-buyin', type: 'number', min, max, step: 1, value: min, required: true, inputmode: 'numeric' });
    const seat = h('select', { id: 'join-seat' }, h('option', { value: '' }, 'Any free seat'), free.map((i) => h('option', { value: i }, `Seat ${i + 1}`)));
    const hint = h('span', { class: 'muted' });
    const sync = () => (hint.textContent = `Balance ${fmtInt(store.balance(detail.asset))} chips. ${hintFor(Number(amount.value) || 0)}`);
    amount.addEventListener('input', sync);
    sync();
    const submit = h('button', { type: 'submit' }, 'Take a seat');
    const form = h('form', { class: 'row form-inline' }, h('label', { for: 'join-buyin' }, 'Buy-in'), amount, h('label', { for: 'join-seat' }, 'Seat'), seat, submit, hint);
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      const body = { buy_in: Number(amount.value) };
      if (seat.value !== '') body.seat = Number(seat.value);
      send(() => api.post(`/v1/tables/${cfg.id}/join`, body));
    });
    return h('section', { class: 'card-panel' }, h('fieldset', { class: 'plain' }, h('legend', null, 'Join this table'), form));
  }

  function seatedPanel() {
    const config = detail.table.config;
    const amount = h('input', { id: 'rebuy-chips', type: 'number', min: 1, step: 1, required: true, inputmode: 'numeric' });
    const hint = h('span', { class: 'muted' });
    const room = () => config.max_buy_in - (detail.table.seats[detail.table.you]?.stack ?? 0);
    const sync = () => {
      amount.max = room();
      hint.textContent = `Room for ${fmtInt(Math.max(0, room()))} more chips. ${hintFor(Number(amount.value) || 0)}`;
    };
    amount.addEventListener('input', sync);
    sync();
    const rebuy = h('form', { class: 'row form-inline' }, h('label', { for: 'rebuy-chips' }, 'Add chips'), amount, h('button', { type: 'submit', class: 'secondary' }, 'Rebuy'), hint);
    rebuy.addEventListener('submit', (event) => {
      event.preventDefault();
      send(() => api.post(`/v1/tables/${cfg.id}/rebuy`, { chips: Number(amount.value) }));
      amount.value = '';
    });
    const leave = h('button', { type: 'button', class: 'danger' }, 'Leave table');
    leave.addEventListener('click', () => send(() => api.post(`/v1/tables/${cfg.id}/leave`)));
    return h('section', { class: 'card-panel' }, h('fieldset', { class: 'plain' }, h('legend', null, 'Your seat'), rebuy, h('p', { class: 'muted' }, 'Rebuy chips are playable from the next hand. Leaving during a hand folds you and returns your stack when it ends.'), leave));
  }

  function drawResult() {
    const hand = detail.table.hand;
    if (!hand?.finished) {
      keyed(result, 'none', () => '');
      return;
    }
    const names = (seats) => seats.map(seatName).join(', ');
    const lines = hand.pots.map((pot, i) => h('li', null, `${i === 0 ? 'Main pot' : `Side pot ${i}`}: ${fmtInt(pot.amount)} to ${names(pot.winners)}`));
    for (const r of hand.returns) lines.push(h('li', null, `Uncalled ${fmtInt(r.amount)} returned to ${seatName(r.seat)}`));
    if (hand.rake > 0) lines.push(h('li', { class: 'muted' }, `Rake ${fmtInt(hand.rake)}`));
    keyed(result, `${detail.table.hand_number}|${detail.revision}`, () => h('section', { class: 'card-panel' }, h('h2', null, `Hand #${detail.table.hand_number} result`), h('ul', { class: 'plain-list' }, lines)));
  }

  // ----- turn countdown ---------------------------------------------------

  // The server publishes when the actor's clock started and when it runs
  // out; both are on the server's clock.
  function tick() {
    const started = detail?.table.turn_started_at;
    const deadline = detail?.turn_deadline;
    for (const bar of felt.querySelectorAll('.turn-timer')) {
      if (!started || !deadline) continue;
      const total = Math.max(1, (deadline - started) / 1000);
      const left = Math.max(0, (deadline - api.serverNow()) / 1000);
      bar.max = total;
      bar.value = left;
      bar.classList.toggle('low', left < 8);
      bar.nextElementSibling.textContent = `${Math.ceil(left)}s`;
    }
  }
  const timer = setInterval(tick, 250);

  const off = live.subscribe(cfg.topic, {
    onData: apply,
    poll: cfg.fetch,
    onGone: gone,
  });
  return {
    destroy() {
      off();
      clearInterval(timer);
    },
  };
}
