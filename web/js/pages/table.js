// The table screen, shared by cash and tournament tables. It always fits one
// viewport: a top bar, the stage (table, seats, board) and a fixed-height
// action dock. Seats sit on the table's rail at equal arc lengths, sized from
// the available perimeter, so they never overlap at any size or seat count.

import * as api from '../api.js';
import { cardEl, slotCard } from '../cards.js';
import { h, render } from '../dom.js';
import { assetLabel, fmtInt, tokenAmount } from '../format.js';
import { live } from '../live.js';
import { prefs } from '../prefs.js';
import { session } from '../session.js';
import { events, refreshAccount, store } from '../store.js';
import { fail, notify } from '../toast.js';
import { amountSheet, avatar, confirmSheet, icon, sheet } from '../ui.js';

export function mountCashTable(root, id) {
  return mountScreen(root, {
    id,
    cash: true,
    topic: `table:${id}`,
    fetch: () => api.fetchTable(id),
    act: (body) => api.post(`/v1/tables/${id}/actions`, body),
    back: '#/lobby',
  });
}

export function mountTournamentTable(root, tournamentId, number) {
  return mountScreen(root, {
    cash: false,
    tournamentId,
    topic: `tournament:${tournamentId}:table:${number}`,
    fetch: () => api.fetchTournamentTable(tournamentId, number),
    act: (body) => api.post(`/v1/tournaments/${tournamentId}/tables/${number}/actions`, body),
    back: `#/tournament/${tournamentId}`,
    title: `Table ${Number(number) + 1}`,
  });
}

// ----- geometry -------------------------------------------------------------------

// A stadium (rounded-rectangle) path through `rect`, walked clockwise from
// the bottom centre. Returns { length, at(s) -> {x, y} }.
function stadium({ x0, y0, x1, y1 }) {
  const w = x1 - x0;
  const hgt = y1 - y0;
  const cx = (x0 + x1) / 2;
  const cy = (y0 + y1) / 2;
  const segs = [];
  const line = (ax, ay, bx, by) => segs.push({ len: Math.hypot(bx - ax, by - ay), at: (t) => ({ x: ax + (bx - ax) * t, y: ay + (by - ay) * t }) });
  const arc = (ox, oy, r, a0, a1) => segs.push({ len: Math.abs(a1 - a0) * r, at: (t) => ({ x: ox + r * Math.cos(a0 + (a1 - a0) * t), y: oy + r * Math.sin(a0 + (a1 - a0) * t) }) });
  if (w >= hgt) {
    const r = hgt / 2;
    line(cx, y1, x0 + r, y1);
    arc(x0 + r, cy, r, Math.PI / 2, (3 * Math.PI) / 2);
    line(x0 + r, y0, x1 - r, y0);
    arc(x1 - r, cy, r, -Math.PI / 2, Math.PI / 2);
    line(x1 - r, y1, cx, y1);
  } else {
    const r = w / 2;
    arc(cx, y1 - r, r, Math.PI / 2, Math.PI);
    line(x0, y1 - r, x0, y0 + r);
    arc(cx, y0 + r, r, Math.PI, 2 * Math.PI);
    line(x1, y0 + r, x1, y1 - r);
    arc(cx, y1 - r, r, 0, Math.PI / 2);
  }
  const length = segs.reduce((n, s) => n + s.len, 0);
  return {
    length,
    at(s) {
      let rest = ((s % length) + length) % length;
      for (const seg of segs) {
        if (rest <= seg.len) return seg.at(seg.len ? rest / seg.len : 0);
        rest -= seg.len;
      }
      return segs[0].at(0);
    },
  };
}

// Seat size and positions for `count` seats in a `w` x `h` stage.
function layout(w, hgt, count) {
  let seatW = Math.max(64, Math.min(132, w * 0.27, hgt * 0.2));
  let geo = null;
  for (let round = 0; round < 4; round += 1) {
    const seatH = seatW * 0.78;
    const heroH = seatW * 0.95 + 16; // room for the status tag under the hero's plate
    const rect = { x0: seatW / 2 + 6, x1: w - seatW / 2 - 6, y0: seatH / 2 + 8, y1: hgt - heroH / 2 - 6 };
    const path = stadium(rect);
    const spacing = path.length / count;
    const needed = Math.hypot(seatW, seatH) * 0.82 + 6;
    geo = { seatW, seatH, rect, path, spacing };
    if (spacing >= needed || seatW <= 52) break;
    seatW = Math.max(52, seatW * (spacing / needed));
  }
  const { rect, path, spacing } = geo;
  const center = { x: (rect.x0 + rect.x1) / 2, y: (rect.y0 + rect.y1) / 2 };
  const spots = [];
  for (let k = 0; k < count; k += 1) {
    const p = path.at(k * spacing);
    // Toward the table's centre line, for bets and the dealer button.
    const half = Math.max(0, Math.abs(rect.x1 - rect.x0) - Math.abs(rect.y1 - rect.y0)) / 2;
    const halfV = Math.max(0, Math.abs(rect.y1 - rect.y0) - Math.abs(rect.x1 - rect.x0)) / 2;
    const target = { x: Math.max(center.x - half, Math.min(center.x + half, p.x)), y: Math.max(center.y - halfV, Math.min(center.y + halfV, p.y)) };
    const dx = target.x - p.x;
    const dy = target.y - p.y;
    const dist = Math.hypot(dx, dy) || 1;
    const ux = dx / dist;
    const uy = dy / dist;
    const reach = Math.min(dist * 0.55, geo.seatH * 0.95);
    spots.push({
      x: p.x,
      y: p.y,
      bet: { x: p.x + ux * reach, y: p.y + uy * reach },
      button: { x: p.x + ux * reach * 0.62 - uy * seatW * 0.42, y: p.y + uy * reach * 0.62 + ux * seatW * 0.42 },
    });
  }
  return { ...geo, spots, center };
}

// Card width and centre of the board: as large as the felt allows, in a
// horizontal band that no seat reaches into (portrait tables have seats along
// the sides). Shrinks the cards only when no such band exists.
function placeBoard(geo) {
  const { rect, spots, seatW, seatH } = geo;
  const feltW = rect.x1 - rect.x0;
  const feltH = rect.y1 - rect.y0;
  const cx = (rect.x0 + rect.x1) / 2;
  const cy = (rect.y0 + rect.y1) / 2;
  const boxes = spots.map((p, k) => {
    const hh = (k === 0 ? seatW * 0.95 : seatH) / 2;
    return { left: p.x - seatW / 2, right: p.x + seatW / 2, top: p.y - hh, bottom: p.y + hh };
  });
  for (let cw = Math.min(58, feltW * 0.15, feltH * 0.21); cw >= 22; cw *= 0.92) {
    const bw = cw * 5 + 16;
    const bh = cw * 1.4 + 64; // pot above, result banner below
    const blocked = boxes.filter((b) => b.right > cx - bw / 2 && b.left < cx + bw / 2);
    for (let step = 0; step <= feltH / 2; step += 4) {
      for (const y of step === 0 ? [cy] : [cy - step, cy + step]) {
        if (y - bh / 2 < rect.y0 || y + bh / 2 > rect.y1) continue;
        if (blocked.every((b) => b.bottom <= y - bh / 2 || b.top >= y + bh / 2)) return { cw, x: cx, y };
      }
    }
  }
  return { cw: 22, x: cx, y: cy };
}

// ----- screen -------------------------------------------------------------------

function mountScreen(root, cfg) {
  let detail = null;
  let pending = false;
  let geometry = null;

  const title = h('div', { class: 'game-title' });
  const balance = h('div', { class: 'game-bal' });
  const bar = h(
    'header',
    { class: 'game-bar' },
    h('a', { class: 'button icon ghost', href: cfg.back, 'aria-label': 'Back' }, icon('back')),
    title,
    balance,
    h('button', { type: 'button', class: 'icon', 'aria-label': 'Table menu', onclick: () => openMenu() }, icon('menu')),
  );
  const tableShape = h(
    'div',
    { class: 'table-shape' },
    h('div', { class: 'felt-brand', 'aria-hidden': 'true' }, icon('spade'), h('b', null, 'NLH'), h('small', null, 'nlhe.top')),
  );
  const board = h('div', { class: 'board', role: 'group', 'aria-label': 'Board' });
  const pot = h('div', { class: 'pot', hidden: true });
  const banner = h('div', { class: 'banner', hidden: true, role: 'status' });
  const center = h('div', { class: 'center' }, pot, board, banner);
  const seatsLayer = h('div', { class: 'seats' });
  const stage = h('div', { class: 'stage', role: 'region', 'aria-label': 'Poker table' }, tableShape, center, seatsLayer);
  const dock = h('div', { class: 'dock' });
  const screen = h('div', { class: 'game' }, bar, stage, dock);
  root.append(screen);

  const asset = () => store.asset(detail.asset);
  const nameOf = (player) => detail.names[player] ?? 'Player';
  const seatName = (seat) => {
    const entry = detail.table.seats[seat];
    return entry ? nameOf(entry.player) : `Seat ${seat + 1}`;
  };
  const isLive = (t) => Boolean(t.hand && !t.hand.finished && t.hand_live);

  // The seats drawn around the table, the viewer's first. Cash tables keep a
  // fixed place for every seat (empty ones are where you sit down);
  // tournament tables, where nobody sits down, spread the players evenly.
  function slots(t) {
    const all = t.seats.map((_, i) => i);
    const shown = cfg.cash ? all : all.filter((i) => t.seats[i]);
    const start = Math.max(0, shown.indexOf(t.you ?? shown[0]));
    return [...shown.slice(start), ...shown.slice(0, start)];
  }

  // ----- data flow ---------------------------------------------------------------

  // Cash revisions only grow: an older push that arrives after a newer action
  // response is dropped. Tournament table revisions are opaque, so those
  // screens refetch after their own actions instead.
  function apply(next) {
    if (cfg.cash && detail && next.revision < detail.revision) return;
    const left = !cfg.cash && detail?.table.you != null && next.table.you == null;
    detail = next;
    draw();
    if (left) follow();
  }

  // A tournament player who leaves this table was moved (rebalancing) or
  // knocked out: follow them to their new table, or back to the overview.
  async function follow() {
    try {
      const overview = await api.fetchTournament(cfg.tournamentId);
      const table = overview.tournament.your_table;
      if (table !== null && overview.tournament.phase === 'running') {
        notify(`You moved to table ${table + 1}.`);
        location.hash = `#/tournament/${cfg.tournamentId}/table/${table}`;
      } else {
        location.hash = cfg.back;
      }
    } catch {
      location.hash = cfg.back;
    }
  }

  async function refetch() {
    try {
      const next = await cfg.fetch();
      detail = next;
      if (geometry) draw();
      else relayout();
    } catch (error) {
      if (error.status === 404) return gone();
      fail(error);
    }
  }

  function gone() {
    fail(new Error('This table is closed.'));
    location.hash = cfg.back;
  }

  async function send(task) {
    if (pending) return;
    pending = true;
    drawDock();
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
      drawDock();
    }
  }

  const act = (action) => send(() => cfg.act({ revision: detail.revision, action }));

  // ----- drawing -------------------------------------------------------------------

  function draw() {
    if (!detail) return;
    drawBar();
    drawStage();
    drawDock();
    tick();
  }

  function drawBar() {
    const t = detail.table;
    const a = cfg.cash ? asset() : store.asset(detail.asset);
    const blinds = cfg.cash ? t.config : t.hand;
    const parts = [];
    if (a) parts.push(assetLabel(a));
    if (blinds) parts.push(`${fmtInt(blinds.small_blind)}/${fmtInt(blinds.big_blind)}`);
    parts.push(`Hand #${fmtInt(t.hand_number)}`);
    render(title, h('strong', null, cfg.title ?? detail.name), h('span', null, parts.join(' · ')));
    if (cfg.cash && session.signedIn && a) {
      const token = tokenAmount(store.balance(a.id), a);
      render(balance, h('span', { class: 'muted' }, 'Balance'), h('strong', { class: 'num' }, fmtInt(store.balance(a.id))), token === null ? null : h('span', { class: 'muted num' }, `${token} ${a.symbol}`));
    } else {
      render(balance);
    }
  }

  function placeAt(el, point) {
    el.style.left = `${point.x}px`;
    el.style.top = `${point.y}px`;
  }

  function drawStage() {
    if (!geometry) return;
    const t = detail.table;
    const hand = t.hand;
    const live_ = isLive(t);
    const order = slots(t);
    if (geometry.spots.length !== Math.max(2, order.length)) {
      relayout();
      return;
    }
    const spotOf = (i) => geometry.spots[order.indexOf(i)];
    const byseat = new Map((hand?.players ?? []).map((p) => [p.seat, p]));
    const finished = Boolean(hand?.finished);
    const winners = new Set(finished ? hand.pots.flatMap((p) => p.winners) : []);
    const canSit = cfg.cash && t.you === null;

    const nodes = [];
    t.seats.forEach((seat, i) => {
      if (!order.includes(i)) return;
      const spot = spotOf(i);
      if (!seat) {
        if (!cfg.cash) return;
        const open = h('button', { type: 'button', class: 'seat-open', disabled: !canSit || pending, 'aria-label': `Sit in seat ${i + 1}`, onclick: () => sit(i) }, canSit ? 'Sit' : '');
        placeAt(open, spot);
        nodes.push(open);
        return;
      }
      const p = byseat.get(i);
      const dealt = Boolean(p?.occupied) && (live_ || finished) && (seat.in_hand || finished);
      const stack = live_ && dealt ? p.stack : seat.stack;
      const won = finished ? (hand.payouts[i] ?? 0) : 0;
      const turn = live_ && hand.actor === i;
      const classes = ['seat'];
      if (i === t.you) classes.push('you');
      if (turn) classes.push('turn');
      if (dealt && p.folded) classes.push('folded');
      if (won > 0 || winners.has(i)) classes.push('winner');
      if (!dealt && live_) classes.push('out');

      let cards = [];
      if (p?.hole_cards && dealt) cards = p.hole_cards.map((c) => cardEl(c, finished && !winners.has(i) ? 'dim' : ''));
      else if (live_ && dealt && !p.folded) cards = [cardEl(null), cardEl(null)];

      let tag = null;
      if (won > 0) tag = h('span', { class: 'tag win' }, `+${fmtInt(won)}`);
      else if (dealt && p.all_in && !finished) tag = h('span', { class: 'tag allin' }, 'All-in');
      else if (dealt && p.folded && live_) tag = h('span', { class: 'tag' }, 'Fold');
      else if (seat.leaving) tag = h('span', { class: 'tag' }, 'Leaving');
      else if (!dealt && live_) tag = h('span', { class: 'tag' }, 'Next hand');

      const name = nameOf(seat.player);
      const el = h(
        'div',
        { class: classes.join(' '), 'aria-label': `${name}${i === t.you ? ' (you)' : ''}, stack ${stack}${turn ? ', to act' : ''}` },
        h('div', { class: 'hole' }, cards),
        h(
          'div',
          { class: 'plate' },
          avatar(name, seat.player),
          h('span', { class: 'who' }, h('span', { class: 'name' }, i === t.you ? 'You' : name), h('span', { class: 'stack' }, fmtInt(stack))),
          turn ? h('span', { class: 'clock' }) : null,
        ),
        tag,
      );
      placeAt(el, spot);
      nodes.push(el);

      if (live_ && dealt && p.street_bet > 0) {
        const bet = h('span', { class: 'bet' }, fmtInt(p.street_bet));
        placeAt(bet, spot.bet);
        nodes.push(bet);
      }
    });
    if (t.button !== null && t.seats[t.button] && (live_ || finished)) {
      const d = h('span', { class: 'dealer', 'aria-label': 'Dealer button' }, 'D');
      placeAt(d, spotOf(t.button).button);
      nodes.push(d);
    }
    render(seatsLayer, nodes);

    const cards = [];
    for (let i = 0; i < 5; i += 1) cards.push(hand && (live_ || finished) && hand.board[i] !== undefined ? cardEl(hand.board[i]) : slotCard());
    render(board, cards);
    const potSize = live_ ? hand.pot : 0;
    pot.hidden = potSize === 0;
    pot.textContent = `Pot ${fmtInt(potSize)}`;

    const seated = t.seats.filter(Boolean).length;
    if (finished && seated >= 2) {
      const paid = hand.payouts.map((amount, seat) => ({ seat, amount })).filter((x) => x.amount > 0);
      banner.className = 'banner';
      banner.textContent = paid.map((x) => `${x.seat === t.you ? 'You win' : `${seatName(x.seat)} wins`} ${fmtInt(x.amount)}`).join(' · ') + (hand.rake > 0 ? ` (rake ${fmtInt(hand.rake)})` : '');
      banner.hidden = paid.length === 0;
    } else if (!live_) {
      banner.className = 'banner info';
      banner.textContent = seated < 2 ? (cfg.cash ? 'Waiting for players' : 'Tournament over') : 'Next hand starting…';
      banner.hidden = false;
    } else {
      banner.hidden = true;
    }
  }

  // ----- the action dock --------------------------------------------------------

  function drawDock() {
    if (!detail) return;
    const t = detail.table;
    const hand = t.hand;
    const mine = isLive(t) && t.you !== null && hand.actor === t.you && hand.legal;
    const key = mine ? `act|${t.hand_number}|${hand.street}|${hand.pot}|${JSON.stringify(hand.legal)}` : `idle|${session.signedIn}|${t.you}|${statusText()}`;
    if (dock.dataset.key !== key) {
      dock.dataset.key = key;
      render(dock, mine ? actionPanel(hand) : idlePanel());
    }
    for (const button of dock.querySelectorAll('button')) button.disabled = pending || button.dataset.off === 'true';
  }

  function statusText() {
    const t = detail.table;
    const hand = t.hand;
    if (isLive(t)) {
      if (hand.actor === null) return 'Dealing…';
      if (t.you !== null && !t.seats[t.you]?.in_hand) return `You play from the next hand · ${seatName(hand.actor)} to act`;
      return `${seatName(hand.actor)} to act`;
    }
    if (t.seats.filter(Boolean).length < 2) return cfg.cash ? 'Waiting for more players' : 'The tournament is over';
    return 'Next hand starting…';
  }

  function idlePanel() {
    const t = detail.table;
    const status = h('p', { class: 'status', 'aria-live': 'polite' }, h('span', { class: 'status-text' }, statusText()), ' ', h('span', { class: 'status-clock num' }));
    const row = h('div', { class: 'main-actions' });
    if (!cfg.cash && t.seats.filter(Boolean).length < 2 && !isLive(t)) {
      row.append(h('a', { class: 'button', href: cfg.back }, 'See the results'));
    } else if (!session.signedIn) {
      row.append(h('a', { class: 'button', href: '#/account' }, 'Sign in to play'));
    } else if (cfg.cash && t.you === null) {
      const free = t.seats.some((s) => !s);
      row.append(h('button', { type: 'button', 'data-off': String(!free), onclick: () => sit(null) }, free ? 'Take a seat' : 'Table full'));
    } else if (cfg.cash) {
      row.append(
        h('button', { type: 'button', class: 'ghost', onclick: rebuy }, 'Add chips'),
        h('button', { type: 'button', class: 'ghost', onclick: leave }, 'Leave table'),
      );
    }
    return [status, row.childElementCount ? row : null];
  }

  function actionPanel(hand) {
    const legal = hand.legal;
    const parts = [];
    const main = h('div', { class: 'main-actions' });
    if (legal.can_fold) main.append(h('button', { type: 'button', class: 'danger', onclick: () => act({ type: 'fold' }) }, 'Fold'));
    if (legal.can_check) main.append(h('button', { type: 'button', class: 'ghost', onclick: () => act({ type: 'check' }) }, 'Check'));
    if (legal.can_call) main.append(h('button', { type: 'button', class: 'good', onclick: () => act({ type: 'call' }) }, 'Call', h('span', { class: 'sub num' }, fmtInt(legal.to_call))));

    const canRaise = legal.min_raise_to !== null && legal.max_raise_to !== null && legal.min_raise_to <= legal.max_raise_to;
    if (canRaise) {
      const { min_raise_to: min, max_raise_to: max, to_call: toCall } = legal;
      const verb = hand.current_bet === 0 ? 'Bet' : 'Raise to';
      const clamp = (n) => Math.min(max, Math.max(min, Math.round(n)));
      const potAfterCall = hand.pot + toCall;
      let value = min;
      const amount = h('span', { class: 'sub num' });
      const go = h('button', { type: 'button', onclick: () => act(value >= max && legal.all_in_to === max ? { type: 'all_in' } : { type: 'raise', to: value }) }, verb, amount);
      const number = h('input', { type: 'number', min, max, step: 1, value: min, inputmode: 'numeric', 'aria-label': `${verb} amount` });
      const slider = h('input', { type: 'range', min, max, step: 1, value: min, 'aria-label': `${verb} amount` });
      const set = (n, from) => {
        value = clamp(n);
        if (from !== slider) slider.value = value;
        if (from !== number) number.value = value;
        amount.textContent = value >= max ? `All-in ${fmtInt(value)}` : fmtInt(value);
      };
      slider.addEventListener('input', () => set(Number(slider.value), slider));
      number.addEventListener('change', () => set(Number(number.value), number));
      set(min);
      const preset = (label, to) => h('button', { type: 'button', class: 'ghost small', onclick: () => set(to) }, label);
      parts.push(
        h(
          'div',
          { class: 'sizing' },
          h('div', { class: 'presets' }, preset('Min', min), preset('½', hand.current_bet + potAfterCall / 2), preset('¾', hand.current_bet + (potAfterCall * 3) / 4), preset('Pot', hand.current_bet + potAfterCall), preset('Max', max)),
          number,
          slider,
        ),
      );
      main.append(go);
    } else if (legal.all_in_to !== null) {
      main.append(h('button', { type: 'button', onclick: () => act({ type: 'all_in' }) }, 'All-in', h('span', { class: 'sub num' }, fmtInt(legal.all_in_to))));
    }
    parts.push(h('p', { class: 'status', 'aria-live': 'assertive' }, 'Your turn ', h('span', { class: 'status-clock num' })), main);
    return parts;
  }

  // ----- seat commands ------------------------------------------------------------

  async function sit(seat) {
    if (!session.signedIn) {
      location.hash = '#/account';
      return;
    }
    const a = asset();
    const { min_buy_in: min, max_buy_in: maxBuy, big_blind: bb } = detail.table.config;
    const have = store.balance(detail.asset);
    if (have < min) {
      notify(`You need at least ${fmtInt(min)} chips of ${assetLabel(a)}. Deposit in the wallet.`);
      return;
    }
    const max = Math.min(maxBuy, have);
    const buyIn = await amountSheet({
      title: seat === null ? 'Buy-in' : `Buy-in, seat ${seat + 1}`,
      min,
      max,
      initial: Math.min(max, bb * 100),
      presets: [
        { label: 'Min', value: min },
        { label: '100 BB', value: bb * 100 },
        { label: 'Max', value: max },
      ],
      describe: (n) => {
        const token = tokenAmount(n, a);
        return { big: `${fmtInt(n)} chips`, detail: `${token === null ? '' : `${token} ${a.symbol} · `}${fmtInt(n / bb)} big blinds · balance ${fmtInt(have)}` };
      },
      confirm: (n) => `Sit with ${fmtInt(n)}`,
    });
    if (buyIn === undefined) return;
    const body = { buy_in: buyIn };
    if (seat !== null) body.seat = seat;
    send(() => api.post(`/v1/tables/${cfg.id}/join`, body));
  }

  async function rebuy() {
    const t = detail.table;
    const room = t.config.max_buy_in - (t.seats[t.you]?.stack ?? 0);
    const have = store.balance(detail.asset);
    const max = Math.min(room, have);
    if (max < 1) {
      notify(room < 1 ? 'Your stack is already at the table maximum.' : 'Your balance is empty.');
      return;
    }
    const a = asset();
    const chips = await amountSheet({
      title: 'Add chips',
      min: 1,
      max,
      initial: max,
      presets: [{ label: 'Max', value: max }],
      describe: (n) => ({ big: `${fmtInt(n)} chips`, detail: `${tokenAmount(n, a) ?? ''} Playable from the next hand. Balance ${fmtInt(have)}.` }),
      confirm: (n) => `Add ${fmtInt(n)}`,
    });
    if (chips !== undefined) send(() => api.post(`/v1/tables/${cfg.id}/rebuy`, { chips }));
  }

  async function leave() {
    const inHand = isLive(detail.table) && detail.table.seats[detail.table.you]?.in_hand;
    const ok = await confirmSheet('Leave the table?', inHand ? 'You fold the current hand; your stack returns to your balance when the hand ends.' : 'Your stack returns to your balance.', 'Leave', 'danger');
    if (ok) send(() => api.post(`/v1/tables/${cfg.id}/leave`));
  }

  function openMenu() {
    sheet('Table', (close) => {
      const t = detail?.table;
      const rows = [];
      if (t && cfg.cash) {
        const c = t.config;
        rows.push(
          h(
            'dl',
            { class: 'facts' },
            fact('Blinds', `${fmtInt(c.small_blind)}/${fmtInt(c.big_blind)}`),
            fact('Buy-in', `${fmtInt(c.min_buy_in)}–${fmtInt(c.max_buy_in)}`),
            fact('Seats', `${t.seats.filter(Boolean).length}/${t.seats.length}`),
            fact('Rake', c.rake.bps ? `${c.rake.bps / 100}%${c.rake.cap ? `, cap ${fmtInt(c.rake.cap)}` : ''}${c.rake.no_flop_no_drop ? ', no flop no drop' : ''}` : 'none'),
          ),
        );
        if (t.you !== null) {
          rows.push(h('div', { class: 'row' }, h('button', { type: 'button', class: 'ghost', onclick: () => (close(), rebuy()) }, 'Add chips'), h('button', { type: 'button', class: 'danger', onclick: () => (close(), leave()) }, 'Leave table')));
        }
      }
      const toggle = (label, on, flip) => h('label', { class: 'row' }, h('input', { type: 'checkbox', checked: on, onchange: flip }), label);
      rows.push(
        h('h3', null, 'Display'),
        toggle('Light theme', prefs.theme === 'light', (e) => (prefs.theme = e.target.checked ? 'light' : 'dark')),
        toggle('Four-colour deck', prefs.deck === 'four', (e) => (prefs.deck = e.target.checked ? 'four' : 'two')),
      );
      return { body: rows };
    });
  }

  // ----- timers and layout ----------------------------------------------------------

  // The actor's clock runs from `turn_started_at` to `turn_deadline`, both on
  // the server's clock.
  function tick() {
    const started = detail?.table.turn_started_at;
    const deadline = detail?.turn_deadline;
    const left = started && deadline ? Math.max(0, (deadline - api.serverNow()) / 1000) : null;
    const total = started && deadline ? Math.max(1, (deadline - started) / 1000) : 1;
    for (const bar of seatsLayer.querySelectorAll('.clock')) {
      bar.style.setProperty('--left', left === null ? 1 : left / total);
      bar.classList.toggle('low', left !== null && left < 8);
    }
    for (const el of dock.querySelectorAll('.status-clock')) el.textContent = left === null || !isLive(detail.table) ? '' : `${Math.ceil(left)}s`;
  }
  const timer = setInterval(tick, 250);

  function relayout() {
    const w = stage.clientWidth;
    const hgt = stage.clientHeight;
    if (!w || !hgt || !detail) return;
    geometry = layout(w, hgt, Math.max(2, slots(detail.table).length));
    const { rect, seatW } = geometry;
    stage.style.setProperty('--seat-w', `${seatW}px`);
    const rail = Math.max(8, Math.min(16, seatW * 0.12));
    stage.style.setProperty('--rail', `${rail}px`);
    tableShape.style.left = `${rect.x0}px`;
    tableShape.style.top = `${rect.y0}px`;
    tableShape.style.width = `${rect.x1 - rect.x0}px`;
    tableShape.style.height = `${rect.y1 - rect.y0}px`;
    const board = placeBoard(geometry);
    stage.style.setProperty('--board-cw', `${board.cw}px`);
    center.style.left = `${board.x}px`;
    center.style.top = `${board.y}px`;
    drawStage();
  }
  const resize = new ResizeObserver(relayout);
  resize.observe(stage);

  const offAccount = events.on((name) => name === 'account' && detail && drawBar());
  const off = live.subscribe(cfg.topic, {
    onData(next) {
      apply(next);
      if (!geometry) relayout();
    },
    poll: cfg.fetch,
    onGone: gone,
  });
  return {
    destroy() {
      off();
      offAccount();
      resize.disconnect();
      clearInterval(timer);
    },
  };
}

function fact(label, value) {
  return h('div', null, h('dt', null, label), h('dd', null, value));
}
