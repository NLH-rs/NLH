// The table: one screen for cash and tournament tables. It owns the whole
// viewport (the dock is hidden): a slim bar on top, the felt in the middle
// and the action dock at the bottom, with no page scrolling at any size.
//
// State flows one way: every view (push, poll or command response) goes
// through a revision-gated feed, and the screen renders the feed's latest
// value. A command's response is offered to the feed at once, so buttons
// appear and disappear without waiting for a push and without a reload.

import * as api from '../core/api.js';
import { h, render, vars } from '../core/dom.js';
import { fmtClock, fmtInt, money } from '../core/format.js';
import { prefs, prefsChanged, setPref } from '../core/prefs.js';
import { go, href } from '../core/router.js';
import { session, sessionChanged } from '../core/session.js';
import { account, assetById, refreshAccount, tableFeed, tournamentFeed, tournamentTableFeed } from '../core/store.js';
import { card, cardSlot } from '../poker/cards.js';
import { feltPath, layoutTable } from '../poker/geometry.js';
import { bestHand, describe, handLabel } from '../poker/handrank.js';
import { brandMark, ROOM_NAME, ROOM_TAGLINE } from '../ui/brand.js';
import { amountControl, avatar, busy, confirmButton, fail, sk, toast } from '../ui/components.js';
import { hurry, yourTurn } from '../ui/feedback.js';
import { icon } from '../ui/icons.js';
import { joinPanel } from '../ui/join.js';

const STREETS = { preflop: 'Pre-flop', flop: 'Flop', turn: 'Turn', river: 'River', showdown: 'Showdown' };

// ----- model ---------------------------------------------------------------------------

/** One shape for cash and tournament table views. */
function normalize(kind, view, tournament) {
  const t = view.table;
  const hand = t.hand ?? null;
  const config =
    kind === 'cash'
      ? t.config
      : { small_blind: hand?.small_blind ?? tournament?.tournament?.blind_level?.small_blind ?? 0, big_blind: hand?.big_blind ?? tournament?.tournament?.blind_level?.big_blind ?? 0, seats: t.seats.length };
  return {
    kind,
    id: view.id,
    name: kind === 'cash' ? view.name : `${tournament?.name ?? 'Tournament'} · Table ${t.id + 1}`,
    asset: assetById(kind === 'cash' ? view.asset : tournament?.asset),
    revision: view.revision,
    deadline: view.turn_deadline ?? null,
    names: view.names ?? {},
    seats: t.seats,
    you: t.you ?? null,
    button: t.button ?? hand?.button ?? null,
    hand,
    handLive: Boolean(t.hand_live),
    handNumber: t.hand_number ?? 0,
    turnStartedAt: t.turn_started_at ?? null,
    handEndedAt: t.hand_ended_at ?? null,
    config,
    buyIn: kind === 'cash' ? view.buy_in ?? null : null,
  };
}

const playerOf = (m, seat) => m.hand?.players?.[seat] ?? null;
const myTurn = (m) => m.you !== null && m.hand && !m.hand.finished && m.hand.actor === m.you;
const nameOf = (m, seat) => {
  const s = m.seats[seat];
  return s ? m.names[s.player] ?? 'Player' : '';
};

/** Chips in front of each seat this street, and the pot already collected. */
function wagers(m) {
  const hand = m.hand;
  if (!hand || hand.finished) return { bets: [], collected: 0 };
  const bets = hand.players.map((p) => (p?.occupied ? p.street_bet : 0));
  return { bets, collected: hand.pot - bets.reduce((a, b) => a + b, 0) };
}

/** Labels for what each seat just did, inferred from two consecutive views. */
function inferActions(prev, next, carried) {
  const out = new Map();
  if (!next.hand || next.hand.finished) return out;
  const sameStreet = prev?.hand && prev.handNumber === next.handNumber && prev.hand.street === next.hand.street;
  if (sameStreet) for (const [k, v] of carried) out.set(k, v);
  if (!prev?.hand || prev.handNumber !== next.handNumber) return out;
  next.hand.players.forEach((p, seat) => {
    const before = prev.hand.players[seat];
    if (!p?.occupied || !before?.occupied) return;
    if (p.folded && !before.folded) out.set(seat, 'Fold');
    else if (p.all_in && !before.all_in) out.set(seat, 'All-in');
    else if (sameStreet && p.street_bet > before.street_bet) {
      out.set(seat, before.street_bet === 0 && prev.hand.current_bet === 0 ? 'Bet' : p.street_bet > prev.hand.current_bet ? 'Raise' : 'Call');
    } else if (sameStreet && prev.hand.actor === seat && next.hand.actor !== seat && p.street_bet === before.street_bet) out.set(seat, 'Check');
  });
  return out;
}

// ----- screen ----------------------------------------------------------------------------

export function mountTable(root, route) {
  const kind = route.name === 'table' ? 'cash' : 'tournament';
  const tournamentId = kind === 'tournament' ? route.id : null;
  const tableNo = kind === 'tournament' ? route.table : null;
  const feed = kind === 'cash' ? tableFeed(route.id) : tournamentTableFeed(route.id, route.table);
  const back = kind === 'cash' ? '#/cash' : href('tournament', tournamentId);

  let model = null;
  let prev = null;
  let tournament = null;
  let lastActions = new Map();
  let chosenSeat = null;
  let preAction = null;
  let preKey = '';
  let dockMode = null; // null | 'topup'
  let menuOpen = false;
  let alertedFor = '';
  let rafId = 0;
  let gone = false;

  const bar = h('header', { class: 'tbar' });
  const switcher = h('nav', { class: 'tswitch', 'aria-label': 'Your other tables' });
  const feltSvg = h('div', { class: 'felt-layer', 'aria-hidden': 'true' });
  const center = h('div', { class: 'felt-center' });
  const seatsLayer = h('div', { class: 'seats-layer' });
  const chipsLayer = h('div', { class: 'chips-layer', 'aria-hidden': 'true' });
  const stage = h('section', { class: 'stage', 'aria-label': 'Poker table' }, feltSvg, center, chipsLayer, seatsLayer);
  const actions = h('footer', { class: 'actions', 'aria-label': 'Your actions' });
  const menu = h('div', { class: 'tmenu', hidden: true, role: 'menu' });
  const announcer = h('p', { class: 'sr-only', 'aria-live': 'assertive' });
  const screen = h('div', { class: 'table-screen' }, bar, switcher, stage, actions, menu, announcer);
  render(root, screen);

  // ----- rendering -----

  function paintBar() {
    const m = model;
    const asset = m?.asset;
    const stakes = m ? `${fmtInt(m.config.small_blind)}/${fmtInt(m.config.big_blind)}` : '';
    const level = tournament?.tournament?.blind_level;
    const next = tournament?.tournament?.next_level_at;
    render(
      bar,
      h('a', { class: 'icon-btn tbar-back', href: back, 'aria-label': kind === 'cash' ? 'Back to the lobby' : 'Back to the tournament' }, icon('back')),
      h(
        'div',
        { class: 'tbar-title' },
        h('strong', null, m?.name ?? 'Loading table…'),
        m
          ? h(
              'span',
              null,
              kind === 'cash'
                ? `${asset?.chain ?? 'Play money'} · NLH ${stakes} · ${m.config.seats === 2 ? 'Heads-up' : `${m.config.seats}-max`}`
                : level
                  ? h('span', { class: 'level' }, `Level ${level.level} · ${stakes}`, next ? h('span', { class: 'next-level', dataset: { at: String(next) } }, '') : null)
                  : stakes,
            )
          : sk('line'),
      ),
      h('button', { type: 'button', class: 'icon-btn tbar-menu', 'aria-label': 'Table menu', 'aria-expanded': String(menuOpen), onclick: toggleMenu }, icon('more')),
    );
  }

  function paintMenu() {
    menu.hidden = !menuOpen;
    if (!menuOpen) return;
    const m = model;
    const seated = m?.you !== null && m?.you !== undefined;
    const item = (iconName, label, onclick, extra = null) => h('button', { type: 'button', role: 'menuitem', class: 'tmenu-item', onclick }, icon(iconName), h('span', null, label), extra);
    const amountsLabel = { chips: 'Chips', coin: m?.asset?.symbol ?? 'Token', bb: 'Big blinds' }[prefs.amounts];
    render(
      menu,
      kind === 'cash' && seated
        ? [
            item('topup', 'Top up chips', () => {
              dockMode = 'topup';
              closeMenu();
              paintActions(true);
            }),
            item('leave', 'Leave table', () => {
              closeMenu();
              leave();
            }),
            h('hr'),
          ]
        : null,
      item('cash', 'Show amounts in', () => {
        const order = ['chips', 'coin', 'bb'];
        setPref('amounts', order[(order.indexOf(prefs.amounts) + 1) % order.length]);
      }, h('em', null, amountsLabel)),
      item(prefs.sound ? 'sound' : 'mute', 'Turn sound', () => setPref('sound', !prefs.sound), h('em', null, prefs.sound ? 'On' : 'Off')),
      item('vibrate', 'Vibration', () => setPref('haptics', !prefs.haptics), h('em', null, prefs.haptics ? 'On' : 'Off')),
      item('cards', 'Deck colours', () => setPref('deck', prefs.deck === 'four' ? 'two' : 'four'), h('em', null, prefs.deck === 'four' ? 'Four' : 'Two')),
      item('felt', 'Felt', () => {
        const order = ['emerald', 'sapphire', 'burgundy', 'graphite'];
        setPref('felt', order[(order.indexOf(prefs.felt) + 1) % order.length]);
      }, h('em', null, prefs.felt[0].toUpperCase() + prefs.felt.slice(1))),
      item(document.documentElement.dataset.theme === 'dark' ? 'sun' : 'moon', 'Theme', () => setPref('theme', document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark'), h('em', null, document.documentElement.dataset.theme === 'dark' ? 'Dark' : 'Light')),
    );
  }

  function toggleMenu() {
    menuOpen = !menuOpen;
    paintMenu();
    paintBar();
  }

  function closeMenu() {
    if (!menuOpen) return;
    menuOpen = false;
    paintMenu();
    paintBar();
  }

  /** Seat indices in screen order: the viewer (or seat 0) at the bottom, then clockwise. */
  function seatOrder(m) {
    const all = m.seats.map((_, i) => i);
    const shown = kind === 'cash' ? all : all.filter((i) => m.seats[i]);
    const anchor = m.you ?? (kind === 'cash' ? 0 : shown[0] ?? 0);
    const start = Math.max(0, shown.indexOf(anchor));
    return [...shown.slice(start), ...shown.slice(0, start)];
  }

  function paintStage() {
    const m = model;
    if (!m) return;
    const w = stage.clientWidth;
    const hgt = stage.clientHeight;
    if (w < 50 || hgt < 50) return;
    const order = seatOrder(m);
    const geo = layoutTable(w, hgt, Math.max(2, order.length), { hero: m.you !== null });
    const { felt, board } = geo;
    const fmt = (chips) => money(chips, m.asset, { mode: prefs.amounts, bigBlind: m.config.big_blind, compact: true });

    // Felt, rail and the room's mark in the middle.
    const rail = Math.max(10, Math.min(22, Math.min(w, hgt) * 0.035));
    render(
      feltSvg,
      svgFelt(w, hgt, felt, rail),
    );

    // Board, pot and result.
    const { bets, collected } = wagers(m);
    const hand = m.hand;
    const showBoard = hand && (hand.board.length || !hand.finished);
    const boardCards = [];
    for (let i = 0; i < 5; i += 1) boardCards.push(hand?.board?.[i] !== undefined ? card(hand.board[i], 'board-card') : cardSlot());
    const winners = hand?.finished ? hand.payouts.map((p, i) => ({ seat: i, amount: p })).filter((x) => x.amount > 0) : [];
    const resultText = winners.length ? winnersText(m, winners) : '';
    const brandY = Math.min(felt.cy + felt.b - 30, board.y + board.height / 2 + Math.max(26, board.cardW * 0.75));
    render(
      center,
      h(
        'div',
        { class: 'felt-brand', vars: { x: `${felt.cx}px`, y: `${hand && (hand.board.length || hand.pot) ? brandY : felt.cy}px`, size: `${Math.max(28, Math.min(72, felt.b * 0.42))}px` } },
        brandMark(),
        h('span', { class: 'fb-name' }, ROOM_NAME),
        h('span', { class: 'fb-tag' }, ROOM_TAGLINE),
      ),
      h(
        'div',
        { class: 'board-wrap', vars: { x: `${board.x}px`, y: `${board.y}px`, cw: `${board.cardW}px` } },
        h('div', { class: 'pot-line' }, hand && !hand.finished && hand.pot ? h('span', { class: 'pot', title: collected !== hand.pot ? `${fmt(collected)} in the middle` : null }, chipStack(hand.pot), h('small', null, 'Pot'), fmt(hand.pot)) : null),
        showBoard ? h('div', { class: 'board', role: 'group', 'aria-label': 'Board' }, boardCards) : null,
        resultText ? h('p', { class: 'result', role: 'status' }, resultText) : m.handLive ? null : h('p', { class: 'waiting' }, waitingText(m)),
      ),
    );

    // Seats.
    const deadline = m.deadline;
    render(
      seatsLayer,
      order.map((seat, k) => seatEl(m, seat, geo.seats[k], { winners, fmt, deadline })),
    );

    // Bets and the dealer button.
    const chipEls = [];
    order.forEach((seat, k) => {
      const spot = geo.seats[k];
      const bet = bets[seat] ?? 0;
      const won = winners.find((x) => x.seat === seat);
      if (bet > 0) chipEls.push(h('div', { class: 'bet', vars: { x: `${spot.bet.x}px`, y: `${spot.bet.y}px` } }, chipStack(bet), h('span', null, fmt(bet))));
      else if (won) chipEls.push(h('div', { class: 'bet bet-won', vars: { x: `${spot.bet.x}px`, y: `${spot.bet.y}px` } }, chipStack(won.amount), h('span', null, `+${fmt(won.amount)}`)));
      if (m.button === seat && m.seats[seat]) chipEls.push(h('div', { class: 'dealer', vars: { x: `${spot.button.x}px`, y: `${spot.button.y}px` }, title: 'Dealer' }, 'D'));
    });
    render(chipsLayer, chipEls);
    vars(stage, { sw: `${geo.seatW}px`, cw: `${board.cardW}px` });
    stage.classList.toggle('portrait', geo.portrait);
  }

  function svgFelt(w, hgt, felt, rail) {
    const outer = feltPath(felt.cx, felt.cy, felt.a + rail * 0.55, felt.b + rail * 0.55, felt.n);
    const inner = feltPath(felt.cx, felt.cy, felt.a - rail * 0.5, felt.b - rail * 0.5, felt.n);
    const line = feltPath(felt.cx, felt.cy, (felt.a - rail * 0.5) * 0.8, (felt.b - rail * 0.5) * 0.74, felt.n);
    const ns = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('viewBox', `0 0 ${w} ${hgt}`);
    svg.setAttribute('class', 'felt-svg');
    const defs = document.createElementNS(ns, 'defs');
    const grad = document.createElementNS(ns, 'radialGradient');
    grad.setAttribute('id', 'felt-grad');
    grad.setAttribute('cx', '50%');
    grad.setAttribute('cy', '45%');
    grad.setAttribute('r', '65%');
    for (const [offset, cls] of [['0%', 'felt-stop-hi'], ['70%', 'felt-stop-mid'], ['100%', 'felt-stop-lo']]) {
      const stop = document.createElementNS(ns, 'stop');
      stop.setAttribute('offset', offset);
      stop.setAttribute('class', cls);
      grad.append(stop);
    }
    defs.append(grad);
    svg.append(defs);
    const path = (d, cls, extra = {}) => {
      const p = document.createElementNS(ns, 'path');
      p.setAttribute('d', d);
      p.setAttribute('class', cls);
      for (const [k, v] of Object.entries(extra)) p.setAttribute(k, v);
      return p;
    };
    svg.append(
      path(outer, 'rail-shadow'),
      path(outer, 'rail', { 'stroke-width': String(rail * 1.1) }),
      path(outer, 'rail-shine', { 'stroke-width': String(Math.max(1, rail * 0.12)) }),
      path(inner, 'felt'),
      path(line, 'felt-line'),
    );
    return svg;
  }

  function seatEl(m, seat, spot, { winners, fmt, deadline }) {
    const s = m.seats[seat];
    const base = { x: `${spot.x}px`, y: `${spot.y}px`, w: `${spot.w}px`, h: `${spot.h}px` };
    if (!s) {
      if (kind !== 'cash') return null;
      const canSit = m.you === null && session.signedIn;
      return h(
        'button',
        {
          type: 'button',
          class: `seat seat-empty${chosenSeat === seat ? ' chosen' : ''}${spot.hero ? ' hero-spot' : ''}`,
          vars: base,
          'aria-label': canSit ? `Sit at seat ${seat + 1}` : `Seat ${seat + 1} is free`,
          disabled: m.you !== null,
          onclick: () => {
            chosenSeat = seat;
            dockMode = null;
            paintStage();
            paintActions(true);
          },
        },
        h('span', { class: 'empty-ring' }, icon('plus')),
        h('span', { class: 'empty-label' }, m.you === null ? 'Sit here' : 'Open'),
      );
    }
    const p = playerOf(m, seat);
    const hero = m.you === seat;
    const acting = m.hand && !m.hand.finished && m.hand.actor === seat;
    const folded = Boolean(p?.occupied && p.folded);
    const inHand = Boolean(s.in_hand && p?.occupied);
    const won = winners.find((x) => x.seat === seat);
    const stack = inHand ? p.stack : s.stack;
    const name = m.names[s.player] ?? 'Player';
    let tag = lastActions.get(seat) ?? null;
    if (won) tag = 'Winner';
    else if (p?.all_in && inHand && !folded) tag = 'All-in';
    else if (s.leaving) tag = 'Leaving';
    else if (s.missed_turns > 0 && !acting) tag = 'Away';
    else if (!inHand && m.handLive) tag = tag ?? 'Next hand';
    const holeCards = inHand && !folded ? p.hole_cards ?? [null, null] : hero && inHand && p?.hole_cards ? p.hole_cards : null;
    const showdown = Boolean(m.hand?.finished && p?.hole_cards && !hero);
    const label = hero && p?.hole_cards && m.hand ? handLabel(p.hole_cards, m.hand.board) : showdown ? handLabel(p.hole_cards, m.hand.board) : '';
    const timer = acting && deadline ? h('span', { class: 'timer', dataset: { deadline: String(deadline), start: String(m.turnStartedAt ?? deadline - 30000) } }) : null;
    return h(
      'div',
      {
        class: `seat${hero ? ' hero' : ''}${acting ? ' acting' : ''}${folded ? ' folded' : ''}${won ? ' winner' : ''}${!inHand && m.handLive ? ' sitting-out' : ''}${showdown ? ' showdown' : ''}`,
        vars: base,
        role: 'group',
        'aria-label': `${name}${hero ? ' (you)' : ''}, ${fmtInt(stack)} chips${acting ? ', to act' : ''}${tag ? `, ${tag}` : ''}`,
      },
      holeCards ? h('div', { class: `seat-cards${hero ? ' hero-cards' : ''}` }, holeCards.map((c) => card(c, 'hole'))) : null,
      h('div', { class: 'seat-avatar' }, avatar(name, s.player), timer),
      h('div', { class: 'seat-plate' }, h('span', { class: 'seat-name' }, hero ? label || 'You' : name), h('span', { class: 'seat-stack' }, fmt(stack))),
      tag ? h('span', { class: `seat-tag tag-${tag.toLowerCase().replace(/[^a-z]/g, '')}` }, tag) : null,
      label && !hero ? h('span', { class: 'seat-hand' }, label) : null,
    );
  }

  function winnersText(m, winners) {
    const fmt = (c) => money(c, m.asset, { mode: prefs.amounts === 'bb' ? 'chips' : prefs.amounts });
    const parts = winners.map(({ seat, amount }) => {
      const p = playerOf(m, seat);
      const made = m.hand.showdown && p?.hole_cards && m.hand.board.length >= 3 ? ` · ${describe(bestHand([...p.hole_cards, ...m.hand.board]))}` : '';
      return `${m.you === seat ? 'You win' : `${nameOf(m, seat) || 'A player who left'} wins`} ${fmt(amount)}${made}`;
    });
    return parts.join(' · ');
  }

  function waitingText(m) {
    const seated = m.seats.filter(Boolean).length;
    if (kind === 'tournament') return tournament?.tournament?.phase === 'finished' ? 'The tournament is over.' : 'Next hand shortly…';
    if (seated < 2) return seated === 0 ? 'Waiting for players. Pick a seat to start the game.' : 'Waiting for one more player…';
    return 'Next hand shortly…';
  }

  function chipStack(amount) {
    const count = Math.min(4, Math.max(1, Math.floor(Math.log10(Math.max(1, amount)))));
    return h('span', { class: 'chipstack', dataset: { n: String(count) } }, Array.from({ length: count }, () => h('i')));
  }

  // ----- action dock -----

  function dockKey(m) {
    if (!m) return 'loading';
    if (gone) return 'gone';
    const seated = m.you !== null;
    if (!seated) return `out:${session.signedIn}:${chosenSeat}:${JSON.stringify(m.buyIn)}:${account.value ? account.balance(m.asset?.id) : '-'}:${tournamentPlace()}`;
    if (dockMode === 'topup') return `topup:${m.seats[m.you]?.stack}:${account.value ? account.balance(m.asset?.id) : '-'}`;
    if (myTurn(m)) return `turn:${m.revision}`;
    const p = playerOf(m, m.you);
    const s = m.seats[m.you];
    const live = m.hand && !m.hand.finished && s?.in_hand && p && !p.folded && !p.all_in;
    return `wait:${live ? `${m.handNumber}:${m.hand.street}:${m.hand.current_bet}:${p.street_bet}` : 'idle'}:${s?.leaving}:${s?.stack === 0}:${preAction ? JSON.stringify(preAction) : ''}`;
  }

  function paintActions(force = false) {
    const key = dockKey(model);
    if (!force && actions.dataset.key === key) return;
    actions.dataset.key = key;
    const m = model;
    actions.className = 'actions';
    if (!m) return render(actions, h('div', { class: 'act-note' }, h('span', { class: 'spinner' }), 'Opening the table…'));
    if (gone) return render(actions, h('div', { class: 'act-note' }, 'This table has closed.'), h('a', { class: 'btn btn-primary', href: back }, 'Back'));
    if (m.you === null) return paintOutside(m);
    if (dockMode === 'topup') return paintTopUp(m);
    if (myTurn(m)) return paintTurn(m);
    return paintWaiting(m);
  }

  function tournamentPlace() {
    const me = tournament?.tournament?.entrants?.find((e) => e.player === session.id);
    return me?.place ?? '';
  }

  function paintOutside(m) {
    if (kind === 'tournament') {
      const entrant = tournament?.tournament?.entrants?.find((e) => e.player === session.id);
      const standing = tournament?.tournament?.standings?.find((x) => x.player === session.id);
      if (entrant?.place) {
        actions.classList.add('tall');
        return render(
          actions,
          h('div', { class: 'act-note big' }, icon('trophy'), h('span', null, `You finished ${ordinal(entrant.place)}`, standing?.prize ? h('strong', null, ` · won ${money(standing.prize, m.asset, { mode: 'coin' })}`) : null)),
          h('a', { class: 'btn btn-primary', href: back }, 'Tournament results'),
        );
      }
      return render(actions, h('div', { class: 'act-note' }, icon('eye'), 'You are watching this table.'), h('a', { class: 'btn btn-ghost', href: back }, 'Tournament lobby'));
    }
    if (!session.signedIn) {
      actions.classList.add('tall');
      return render(actions, joinPanel({ intro: 'Create your player to take a seat. It takes five seconds.', onReady: () => paintActions(true) }));
    }
    const free = m.seats.filter((x) => !x).length;
    if (!free) return render(actions, h('div', { class: 'act-note' }, icon('users'), 'This table is full.'), h('a', { class: 'btn btn-primary', href: back }, 'Find another table'));
    if (!account.value) return render(actions, h('div', { class: 'act-note' }, h('span', { class: 'spinner' }), 'Loading your balance…'));
    const range = m.buyIn ?? { min: m.config.min_buy_in, max: m.config.max_buy_in };
    const balance = account.balance(m.asset?.id);
    const max = Math.min(range.max, balance);
    if (max < range.min) {
      return render(
        actions,
        h('div', { class: 'act-note' }, icon('info'), `The buy-in is at least ${money(range.min, m.asset, { mode: 'coin' })}; your balance is ${money(balance, m.asset, { mode: 'coin' })}.`),
        m.asset?.unit ? h('a', { class: 'btn btn-primary', href: `${href('cashier', 'deposit')}?asset=${encodeURIComponent(m.asset.id)}` }, 'Deposit') : h('a', { class: 'btn btn-ghost', href: back }, 'Lobby'),
      );
    }
    actions.classList.add('tall');
    const bb = m.config.big_blind;
    const start = Math.min(max, Math.max(range.min, bb * 100));
    const control = amountControl({
      min: range.min,
      max,
      value: start,
      asset: m.asset,
      label: 'Buy-in',
      presets: [
        { label: 'Min', value: range.min },
        { label: '100 BB', value: start },
        { label: 'Max', value: max },
      ],
    });
    const sit = h('button', { type: 'button', class: 'btn btn-primary btn-lg' }, icon('seat'), chosenSeat === null ? 'Sit at any seat' : `Sit at seat ${chosenSeat + 1}`);
    sit.addEventListener('click', () =>
      busy(sit, async () => {
        try {
          const view = await api.post(`/v1/tables/${m.id}/join`, { buy_in: control.value, seat: chosenSeat ?? undefined });
          chosenSeat = null;
          feed.offer(view);
          refreshAccount();
        } catch (error) {
          if (error.code === 'seat_unavailable') chosenSeat = null;
          throw error;
        }
      }),
    );
    render(
      actions,
      h('div', { class: 'act-head' }, h('strong', null, range.min > m.config.min_buy_in ? 'Buy-in (at least what you left with)' : 'Buy-in'), h('span', { class: 'muted' }, `Balance ${money(balance, m.asset, { mode: 'coin' })}`)),
      control.el,
      h('div', { class: 'act-row' }, sit),
    );
  }

  function paintTopUp(m) {
    const s = m.seats[m.you];
    const balance = account.balance(m.asset?.id);
    const minAdd = Math.max(1, m.config.min_buy_in - s.stack);
    const maxAdd = Math.min(m.config.max_buy_in - s.stack, balance);
    actions.classList.add('tall');
    const cancel = h('button', { type: 'button', class: 'btn btn-ghost', onclick: () => ((dockMode = null), paintActions(true)) }, 'Cancel');
    if (maxAdd < minAdd) {
      return render(actions, h('div', { class: 'act-note' }, icon('info'), s.stack >= m.config.max_buy_in ? 'Your stack is at the table maximum.' : 'Not enough balance to top up.'), h('div', { class: 'act-row' }, cancel));
    }
    const control = amountControl({ min: minAdd, max: maxAdd, value: maxAdd, asset: m.asset, label: 'Top up', presets: [{ label: 'Min', value: minAdd }, { label: 'To max', value: maxAdd }] });
    const add = h('button', { type: 'button', class: 'btn btn-primary' }, icon('topup'), 'Add chips');
    add.addEventListener('click', () =>
      busy(add, async () => {
        const view = await api.post(`/v1/tables/${m.id}/rebuy`, { chips: control.value });
        dockMode = null;
        feed.offer(view);
        refreshAccount();
        paintActions(true);
        toast('Chips added. They play from the next hand.', { kind: 'success' });
      }),
    );
    render(actions, h('div', { class: 'act-head' }, h('strong', null, 'Top up'), h('span', { class: 'muted' }, `Stack ${fmtInt(s.stack)} · balance ${money(balance, m.asset, { mode: 'coin' })}`)), control.el, h('div', { class: 'act-row' }, cancel, add));
  }

  function paintTurn(m) {
    const legal = m.hand.legal;
    const p = playerOf(m, m.you);
    const fmt = (c) => money(c, m.asset, { mode: prefs.amounts, bigBlind: m.config.big_blind });
    const potAfterCall = m.hand.pot + (legal.to_call ?? 0);
    const canRaise = legal.min_raise_to !== null && legal.min_raise_to !== undefined && legal.max_raise_to >= legal.min_raise_to;
    const opening = m.hand.current_bet === 0;
    actions.classList.add('turn');
    const row = h('div', { class: 'act-row act-main' });
    const fold = h('button', { type: 'button', class: 'btn act-fold', 'aria-keyshortcuts': 'F', onclick: () => send({ type: 'fold' }) }, h('span', null, 'Fold'), h('kbd', null, 'F'));
    const passive = legal.can_check
      ? h('button', { type: 'button', class: 'btn act-call', 'aria-keyshortcuts': 'C', onclick: () => send({ type: 'check' }) }, h('span', null, 'Check'), h('kbd', null, 'C'))
      : legal.can_call
        ? h('button', { type: 'button', class: 'btn act-call', 'aria-keyshortcuts': 'C', onclick: () => send({ type: 'call' }) }, h('span', null, `Call ${fmt(Math.min(legal.to_call, p.stack))}`), h('kbd', null, 'C'))
        : null;
    let sizing = null;
    let raiseBtn = null;
    if (canRaise) {
      const street = m.hand.current_bet;
      const fraction = (f) => Math.round(street + legal.to_call + f * potAfterCall);
      const presets = [
        { label: 'Min', value: legal.min_raise_to },
        { label: '½ pot', value: fraction(0.5) },
        { label: '¾ pot', value: fraction(0.75) },
        { label: 'Pot', value: fraction(1) },
        { label: 'All-in', value: legal.max_raise_to },
      ].filter((x, i, arr) => x.value >= legal.min_raise_to && x.value <= legal.max_raise_to && arr.findIndex((y) => y.value === x.value) === i);
      const label = h('span', null, '');
      raiseBtn = h('button', { type: 'button', class: 'btn act-raise', 'aria-keyshortcuts': 'R' }, label, h('kbd', null, 'R'));
      sizing = amountControl({
        min: legal.min_raise_to,
        max: legal.max_raise_to,
        value: legal.min_raise_to,
        asset: m.asset,
        label: opening ? 'Bet size' : 'Raise to',
        presets,
        onChange: (v) => paintRaise(v),
      });
      const paintRaise = (v) => {
        label.textContent = v >= legal.max_raise_to ? `All-in ${fmt(v)}` : `${opening ? 'Bet' : 'Raise to'} ${fmt(v)}`;
      };
      paintRaise(sizing.value);
      raiseBtn.addEventListener('click', () => {
        const to = sizing.value;
        send(to >= legal.max_raise_to && legal.all_in_to === legal.max_raise_to ? { type: 'all_in' } : { type: 'raise', to });
      });
    } else if (legal.all_in_to && !legal.can_call) {
      raiseBtn = h('button', { type: 'button', class: 'btn act-raise', onclick: () => send({ type: 'all_in' }) }, `All-in ${fmt(legal.all_in_to)}`);
    }
    render(row, fold, passive, raiseBtn);
    render(actions, h('div', { class: 'turn-clock' }, h('span', { class: 'turn-bar' })), sizing ? sizing.el : null, row);
    actions.querySelector('.act-call, .act-fold')?.focus({ preventScroll: true });
  }

  function paintWaiting(m) {
    const s = m.seats[m.you];
    const p = playerOf(m, m.you);
    const live = m.hand && !m.hand.finished && s?.in_hand && p && !p.folded && !p.all_in;
    if (s?.leaving) {
      return render(actions, h('div', { class: 'act-note' }, icon('leave'), 'You leave the table when this hand ends.'), h('a', { class: 'btn btn-ghost', href: back }, 'Lobby'));
    }
    if (kind === 'cash' && s && s.stack === 0 && !(p && s.in_hand && !p.folded)) {
      return render(
        actions,
        h('div', { class: 'act-note' }, icon('topup'), 'Out of chips. Top up to keep playing.'),
        h('div', { class: 'act-row' }, leaveButton(), h('button', { type: 'button', class: 'btn btn-primary', onclick: () => ((dockMode = 'topup'), paintActions(true)) }, 'Top up')),
      );
    }
    if (!live) {
      const note = !m.handLive || m.hand?.finished ? 'Next hand shortly…' : p?.folded ? 'Folded. Waiting for the next hand.' : p?.all_in ? 'All-in. Good luck!' : 'You are dealt in from the next hand.';
      return render(actions, h('div', { class: 'act-note' }, icon('clock'), note), kind === 'cash' ? h('div', { class: 'act-row' }, leaveButton(), h('button', { type: 'button', class: 'btn btn-ghost', onclick: () => ((dockMode = 'topup'), paintActions(true)) }, icon('topup'), 'Top up')) : null);
    }
    // Pre-actions: decided now, played the moment the turn comes.
    const toCall = Math.max(0, m.hand.current_bet - p.street_bet);
    const fmt = (c) => money(c, m.asset, { mode: prefs.amounts, bigBlind: m.config.big_blind });
    const options = toCall === 0
      ? [
          { key: 'check_fold', label: 'Check / Fold' },
          { key: 'check', label: 'Check' },
          { key: 'call_any', label: 'Call any' },
        ]
      : [
          { key: 'fold', label: 'Fold' },
          { key: `call:${toCall}`, label: `Call ${fmt(Math.min(toCall, p.stack))}` },
          { key: 'call_any', label: 'Call any' },
        ];
    const chosen = preAction ? (preAction.call ? `call:${preAction.call}` : preAction.kind) : null;
    render(
      actions,
      h('div', { class: 'act-head' }, h('span', { class: 'muted' }, `${STREETS[m.hand.street] ?? ''} · waiting for ${nameOf(m, m.hand.actor) || 'the next player'}`)),
      h(
        'div',
        { class: 'act-row pre', role: 'group', 'aria-label': 'Act in advance' },
        options.map((o) =>
          h(
            'button',
            {
              type: 'button',
              class: 'btn pre-btn',
              'aria-pressed': String(chosen === o.key),
              onclick: () => {
                preAction = chosen === o.key ? null : o.key.startsWith('call:') ? { call: toCall } : { kind: o.key };
                preKey = `${m.handNumber}:${m.hand.street}`;
                paintActions(true);
              },
            },
            h('span', { class: 'pre-box', 'aria-hidden': 'true' }),
            o.label,
          ),
        ),
      ),
    );
  }

  function leaveButton() {
    return confirmButton({ label: 'Leave', confirmLabel: 'Tap again to leave', iconName: 'leave', className: 'btn-ghost', onConfirm: () => leave() });
  }

  async function leave() {
    try {
      const view = await api.post(`/v1/tables/${model.id}/leave`);
      preAction = null;
      feed.offer(view);
      refreshAccount();
      toast(view.table.you === null ? 'You left the table. Your chips are back in your balance.' : 'You leave when this hand ends.', { kind: 'success' });
    } catch (error) {
      fail(error);
    }
  }

  let sending = false;
  async function send(action) {
    if (sending || !model) return;
    sending = true;
    preAction = null;
    actions.classList.add('sending');
    try {
      if (kind === 'cash') {
        feed.offer(await api.post(`/v1/tables/${model.id}/actions`, { revision: model.revision, action }));
      } else {
        const overview = await api.post(`/v1/tournaments/${tournamentId}/tables/${tableNo}/actions`, { revision: model.revision, action });
        tournamentFeed(tournamentId).offer(overview);
        await feed.refresh();
      }
    } catch (error) {
      // A stale revision only means a newer view is on its way: fetch it.
      if (error.code === 'stale_revision' || error.code === 'not_your_turn') feed.refresh();
      else fail(error);
    } finally {
      sending = false;
      actions.classList.remove('sending');
    }
  }

  /** Plays a pre-action the moment the turn arrives, if it still applies. */
  function runPreAction(m) {
    if (!preAction || !myTurn(m)) return false;
    if (preKey !== `${m.handNumber}:${m.hand.street}` && !preAction.kind?.startsWith('call_any')) {
      preAction = null;
      return false;
    }
    const legal = m.hand.legal;
    const pa = preAction;
    if (pa.kind === 'check_fold') send(legal.can_check ? { type: 'check' } : { type: 'fold' });
    else if (pa.kind === 'fold') send({ type: 'fold' });
    else if (pa.kind === 'check') {
      if (!legal.can_check) {
        preAction = null;
        return false;
      }
      send({ type: 'check' });
    } else if (pa.kind === 'call_any') send(legal.can_check ? { type: 'check' } : legal.can_call ? { type: 'call' } : { type: 'all_in' });
    else if (pa.call) {
      if (!legal.can_call || legal.to_call !== pa.call) {
        preAction = null;
        return false;
      }
      send({ type: 'call' });
    }
    return true;
  }

  // ----- clocks -----

  function tick() {
    const now = api.serverNow();
    for (const el of stage.querySelectorAll('.timer')) {
      const deadline = Number(el.dataset.deadline);
      const start = Number(el.dataset.start);
      const left = Math.max(0, deadline - now);
      const frac = Math.max(0, Math.min(1, left / Math.max(1, deadline - start)));
      vars(el, { left: frac.toFixed(4) });
      el.classList.toggle('low', left < 8000);
    }
    const bar2 = actions.querySelector('.turn-bar');
    if (bar2 && model?.deadline) {
      const left = Math.max(0, model.deadline - now);
      const total = Math.max(1, model.deadline - (model.turnStartedAt ?? model.deadline - 30000));
      vars(bar2, { left: (left / total).toFixed(4) });
      bar2.classList.toggle('low', left < 8000);
      const key = `${model.revision}`;
      if (left < 8000 && alertedFor !== `hurry:${key}`) {
        alertedFor = `hurry:${key}`;
        hurry();
      }
    }
    const next = bar.querySelector('.next-level');
    if (next) next.textContent = ` · next in ${fmtClock((Number(next.dataset.at) - now) / 1000)}`;
    rafId = requestAnimationFrame(tick);
  }

  // ----- data -----

  function apply(view) {
    if (!view) {
      gone = true;
      paintActions();
      return;
    }
    gone = false;
    const next = normalize(kind, view, tournament);
    lastActions = inferActions(model, next, lastActions);
    prev = model;
    model = next;
    if (chosenSeat !== null && model.seats[chosenSeat]) chosenSeat = null;
    if (model.you === null && dockMode) dockMode = null;
    if (prev && prev.handNumber !== model.handNumber) preAction = null;
    if (myTurn(model)) {
      const turnKey = `${model.handNumber}:${model.hand.street}:${model.revision}`;
      if (!runPreAction(model) && alertedFor !== turnKey && !alertedFor.startsWith(`hurry:${model.revision}`)) {
        alertedFor = turnKey;
        if (!prev || !myTurn(prev)) {
          yourTurn();
          announcer.textContent = 'Your turn.';
        }
      }
    }
    paintBar();
    // The dock first: its height decides the stage the felt is laid out in.
    paintActions();
    paintStage();
    if (menuOpen) paintMenu();
  }

  const releases = [];
  releases.push(feed.use(apply));
  if (kind === 'tournament') {
    releases.push(
      tournamentFeed(tournamentId).use((overview) => {
        if (!overview) return;
        tournament = overview;
        const t = overview.tournament;
        const me = t.entrants.find((e) => e.player === session.id);
        // Follow the player when the tournament moves them to another table.
        if (me && me.place === null && t.your_table !== null && t.your_table !== undefined && t.your_table !== tableNo) {
          toast(`You moved to table ${t.your_table + 1}.`);
          go(href('tournament', tournamentId, 'table', t.your_table), { replace: true });
          return;
        }
        if (model) {
          model = normalize(kind, feed.value, tournament);
          paintBar();
        }
        paintActions();
      }),
    );
  }

  // The switcher: other cash tables you sit at, flashing when it is your turn there.
  const others = new Map();
  function syncOthers() {
    const tables = (account.value?.me?.games?.tables ?? []).filter((t) => t.id !== route.id);
    const ids = new Set(tables.map((t) => t.id));
    for (const [id, entry] of others) {
      if (!ids.has(id)) {
        entry.release();
        others.delete(id);
      }
    }
    for (const t of tables) {
      if (others.has(t.id)) continue;
      const entry = { info: t, turn: false, release: null };
      entry.release = tableFeed(t.id).use((view) => {
        const turn = Boolean(view && view.table.you !== null && view.table.hand && !view.table.hand.finished && view.table.hand.actor === view.table.you);
        if (turn !== entry.turn) {
          entry.turn = turn;
          paintSwitcher();
        }
      });
      others.set(t.id, entry);
    }
    paintSwitcher();
  }
  function paintSwitcher() {
    switcher.hidden = others.size === 0;
    render(
      switcher,
      [...others.values()].map(({ info, turn }) =>
        h('a', { class: `tswitch-item${turn ? ' turn' : ''}`, href: href('table', info.id), 'aria-label': `${info.name}${turn ? ', your turn' : ''}` }, h('span', { class: 'dot' }), info.name),
      ),
    );
  }
  if (kind === 'cash') {
    releases.push(account.changed.on(syncOthers));
    syncOthers();
  }

  releases.push(account.changed.on(() => paintActions()));
  releases.push(sessionChanged.on(() => paintActions(true)));
  releases.push(prefsChanged.on(() => (paintStage(), paintActions(true), paintMenu())));

  const resize = new ResizeObserver(() => paintStage());
  resize.observe(stage);

  function onKey(event) {
    if (event.target.closest?.('input, textarea') || event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === 'Escape') return closeMenu();
    if (!model || !myTurn(model)) return;
    const key = event.key.toLowerCase();
    const pick = { f: '.act-fold', c: '.act-call', r: '.act-raise' }[key];
    if (pick) {
      event.preventDefault();
      actions.querySelector(pick)?.click();
    }
  }
  function onOutside(event) {
    if (menuOpen && !menu.contains(event.target) && !event.target.closest('.tbar-menu')) closeMenu();
  }
  document.addEventListener('keydown', onKey);
  document.addEventListener('pointerdown', onOutside);

  if (!model) render(center, h('div', { class: 'stage-skeleton', role: 'status', 'aria-label': 'Opening the table' }, sk('circle', 'sk-felt'), h('div', { class: 'sk-board' }, Array.from({ length: 5 }, () => sk('box')))));
  paintBar();
  paintActions();
  rafId = requestAnimationFrame(tick);

  return {
    destroy() {
      for (const release of releases) release();
      for (const entry of others.values()) entry.release();
      resize.disconnect();
      cancelAnimationFrame(rafId);
      document.removeEventListener('keydown', onKey);
      document.removeEventListener('pointerdown', onOutside);
    },
  };
}

function ordinal(n) {
  const v = n % 100;
  const suffix = v >= 11 && v <= 13 ? 'th' : ['th', 'st', 'nd', 'rd'][n % 10] ?? 'th';
  return `${n}${suffix}`;
}
