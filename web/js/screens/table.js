// The table: one screen for cash and tournament tables. It owns the whole
// viewport (the dock is hidden): the felt fills it, with the back and menu
// buttons floating in its top corners and the action island at the bottom,
// with no page scrolling at any size. The table's name, stakes and size are
// printed on the felt under the room's brand; voice and video chat, the
// player's other tables and the settings live in the table menu.
//
// State flows one way: every view (push, poll or command response) goes
// through a revision-gated feed, and the screen renders the feed's latest
// value. A command's response is offered to the feed at once, so buttons
// appear and disappear without waiting for a push and without a reload.

import * as api from '../core/api.js';
import { h, render, vars } from '../core/dom.js';
import { fmtInt, money } from '../core/format.js';
import { felts, prefs, prefsChanged, setPref } from '../core/prefs.js';
import { go, href } from '../core/router.js';
import { setMeta } from '../core/meta.js';
import { notesChanged } from '../core/players.js';
import { session, sessionChanged } from '../core/session.js';
import { account, assetById, refreshAccount, tableFeed, tournamentFeed, tournamentTableFeed } from '../core/store.js';
import { card, cardSlot } from '../poker/cards.js';
import { bestHand, describe, handLabel } from '../poker/handrank.js';
import { roomName } from '../ui/brand.js';
import { amountControl, busy, confirmButton, emptyState, fail, sk, toast } from '../ui/components.js';
import { hurry, yourTurn } from '../ui/feedback.js';
import { icon } from '../ui/icons.js';
import { joinPanel } from '../ui/join.js';
import { handList } from '../ui/hands.js';
import { playerPanel } from '../ui/playerpanel.js';
import { playerSeat } from '../ui/seat.js';
import { room, roomChanged } from '../core/room.js';
import { VoiceRoom, voiceSupported } from '../rtc/voice.js';
import { betChips, chipStack, createStage, dealerButton } from '../ui/stage.js';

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
    name: kind === 'cash' ? view.name : `${tournament?.name ?? 'Tournament'} | Table ${t.id + 1}`,
    asset: assetById(kind === 'cash' ? view.asset : tournament?.asset),
    revision: view.revision,
    lastHand: view.last_hand ?? null,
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
    game: kind === 'cash' ? view.game : null,
  };
}

// The voice chat follows a player whom the tournament moves to another table:
// what they had on is restored there (the browser keeps the permission).
let voiceCarry = null; // { tournament, mic, cam }

/** Whether the room offers voice chat at this table (to its seated players) in this browser. */
function voiceOffered(m) {
  const v = room.voice;
  return Boolean(v?.enabled && m && voiceSupported() && (v.real_money || m.asset?.kind === 'play'));
}

/** Whether the viewer may use the voice chat here: offered, and seated. */
const voiceAllowed = (m) => voiceOffered(m) && m.you !== null;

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
  const back = kind === 'cash' ? '/' : href('tournament', tournamentId);

  let model = null;
  let prev = null;
  let tournament = null;
  let lastActions = new Map();
  let chosenSeat = null;
  let preAction = null;
  let preKey = '';
  let dockMode = null; // null | 'topup'
  let menuOpen = false;
  let panel = null; // { key, el, destroy }: the player or history pane over the felt
  let alertedFor = '';
  let rafId = 0;
  let gone = false;
  let voice = null; // VoiceRoom while the viewer uses the voice chat here
  let speaking = new Set();
  let spotlight = null; // player whose camera is shown large
  const others = new Map(); // the viewer's other cash tables: id -> { info, turn, release }

  const bar = h('header', { class: 'tbar tbar-float' });
  const heading = h('h1', { class: 'sr-only' }, 'Poker table');
  // The corner buttons are 40px with an 8px margin: keep seats from under them.
  const stageView = createStage({ scene: () => buildScene(), label: 'Poker table', corners: 52 });
  const stage = stageView.el;
  const spotVideo = h('video', { class: 'seat-video-el', autoplay: true, playsinline: true, 'aria-hidden': 'true', onclick: () => closeSpotlight() });
  spotVideo.muted = true;
  const spot = h('div', { class: 'video-spotlight', hidden: true, role: 'dialog', 'aria-label': 'Camera' });
  stage.append(spot);
  const paintStage = () => {
    stageView.paint();
    paintSpotlight();
    // A moved <video> can pause; keep every camera tile playing.
    for (const video of stage.querySelectorAll('video')) if (video.paused) video.play().catch(() => {});
  };
  const actions = h('footer', { class: 'actions', 'aria-label': 'Your actions' });
  const menu = h('div', { class: 'tmenu', hidden: true, role: 'menu' });
  const announcer = h('p', { class: 'sr-only', 'aria-live': 'assertive' });
  const screen = h('div', { class: 'table-screen' }, heading, stage, bar, actions, menu, announcer);
  render(root, screen);

  // ----- rendering -----

  /** The table's short line on the felt: its name and size (a tournament: the table and the blinds). */
  function tableInfo(m) {
    if (!m) return null;
    if (kind === 'cash') return `${m.name} · ${m.config.seats === 2 ? 'Heads-up' : `${m.config.seats}-max`}`;
    return `Table ${tableNo + 1} · ${fmtInt(m.config.small_blind)}/${fmtInt(m.config.big_blind)}`;
  }

  /** The corner buttons over the felt: back, and the menu with what is going on behind it. */
  function paintBar() {
    const m = model;
    const turnElsewhere = [...others.values()].some((entry) => entry.turn);
    const live = voice?.state === 'connected';
    const badge = turnElsewhere ? 'turn' : live ? 'voice' : voice?.active ? 'voice-wait' : '';
    const label = `Table menu${turnElsewhere ? ': your turn at another table' : live ? ': voice chat on' : ''}`;
    const info = tableInfo(m);
    heading.textContent = info ?? 'Poker table';
    stage.setAttribute('aria-label', m ? `Poker table ${m.name}` : 'Poker table');
    render(
      bar,
      h('a', { class: 'icon-btn tbar-back', href: back, 'aria-label': kind === 'cash' ? 'Back to the lobby' : 'Back to the tournament' }, icon('back')),
      h(
        'button',
        { type: 'button', class: 'icon-btn tbar-menu', 'aria-label': label, 'aria-haspopup': 'menu', 'aria-expanded': String(menuOpen), onclick: toggleMenu },
        icon('more'),
        badge ? h('span', { class: `tbar-badge is-${badge}`, 'aria-hidden': 'true' }) : null,
      ),
    );
  }

  // ----- voice and video chat -----

  function voicePath() {
    return kind === 'cash' ? `/v1/tables/${encodeURIComponent(route.id)}/voice` : `/v1/tournaments/${encodeURIComponent(tournamentId)}/tables/${tableNo}/voice`;
  }

  function voiceRoom() {
    if (voice) return voice;
    voice = new VoiceRoom({ path: voicePath(), me: session.id });
    let shown = voice.state;
    voice.changed.on(() => {
      paintBar();
      paintStage();
      if (menuOpen) paintMenu();
      if (voice.state === 'failed' && shown !== 'failed' && voice.error) toast(voice.error, { kind: 'error', timeout: voice.unreachable ? 12000 : undefined });
      // A working connection dropped: say it once; the button pulses while it retries.
      if (voice.state === 'connecting' && voice.reconnecting && shown === 'connected') toast('Voice chat disconnected. Reconnecting…');
      // Nobody else listening is the usual reason "they cannot hear me": say so once per join.
      if (voice.state === 'connected' && shown !== 'connected') {
        const joined = voice;
        setTimeout(() => {
          if (joined === voice && joined.state === 'connected' && !joined.peers.size) toast('Nobody else is in the voice chat yet. Players at this table hear you once they join it from the table menu.');
        }, 2500);
      }
      shown = voice.state;
    });
    voice.speaking.on((next) => {
      speaking = next;
      for (const el of stage.querySelectorAll('.seat[data-player]')) el.classList.toggle('speaking', speaking.has(el.dataset.player));
      if (spotlight) spot.classList.toggle('speaking', speaking.has(spotlight));
    });
    return voice;
  }

  async function voiceToggle(which, button) {
    const v = voiceRoom();
    try {
      if (which === 'listen') {
        if (v.active) v.leave();
        else await v.join();
      } else if (which === 'mic') await v.setMic(!v.mic);
      else await v.setCam(!v.cam);
    } catch (error) {
      toast(error.message, { kind: 'error' });
    }
    // The menu repaints with the new state: keep the focus on the same toggle.
    const target = menu.querySelector(`[data-voice="${which}"]`) ?? button;
    if (target?.isConnected && (button === document.activeElement || !document.activeElement || document.activeElement === document.body)) target.focus({ preventScroll: true });
  }

  /**
   * Voice and video chat in the table menu: listen, microphone and camera as
   * three toggles in one row (the microphone and camera join the chat too).
   * A spectator sees why they cannot join yet.
   */
  function voiceGroup(m) {
    if (!voiceOffered(m)) return null;
    if (!voiceAllowed(m)) {
      return h('div', { class: 'tmenu-group' }, h('p', { class: 'tmenu-note' }, icon('headphones'), h('span', null, 'Take a seat to talk, listen and show your camera at this table.')));
    }
    const v = voice;
    const on = Boolean(v?.active);
    const pending = v?.state === 'connecting';
    const live = v?.state === 'connected';
    const peers = live ? v.peers.size : 0;
    const state = !on ? 'Off' : pending ? (v.reconnecting ? 'Reconnecting…' : 'Connecting…') : peers ? `${peers} other${peers === 1 ? '' : 's'} in it` : 'Nobody else yet';
    const toggle = (which, active, iconOn, iconOff, text, label) =>
      h(
        'button',
        {
          type: 'button',
          class: `tmenu-toggle${active && (which !== 'listen' || live) ? ' is-on' : ''}${which === 'listen' && pending ? ' is-pending' : ''}`,
          'aria-pressed': String(active),
          'aria-label': label,
          dataset: { voice: which },
          onclick: (event) => voiceToggle(which, event.currentTarget),
        },
        icon(active ? iconOn : iconOff),
        h('span', null, text),
      );
    return h(
      'div',
      { class: 'tmenu-group', role: 'group', 'aria-label': 'Voice and video chat' },
      h('p', { class: 'tmenu-label' }, h('span', null, 'Voice and video'), h('em', null, state)),
      h(
        'div',
        { class: 'tmenu-toggles' },
        toggle('listen', on, 'headphones', 'headphones', on ? 'Leave' : 'Join', on ? 'Leave the voice chat' : 'Join the voice chat'),
        toggle('mic', Boolean(v?.mic), 'mic', 'mic_off', 'Mic', v?.mic ? 'Turn your microphone off' : 'Turn your microphone on'),
        toggle('cam', Boolean(v?.cam), 'cam', 'cam_off', 'Camera', v?.cam ? 'Turn your camera off' : 'Turn your camera on'),
      ),
    );
  }

  function paintSpotlight() {
    const source = spotlight ? voice?.videoFor(spotlight) : null;
    if (!source) {
      spotlight = null;
      spot.hidden = true;
      spotVideo.srcObject = null;
      return;
    }
    if (spotVideo.srcObject !== source.srcObject) spotVideo.srcObject = source.srcObject;
    spot.classList.toggle('speaking', speaking.has(spotlight));
    if (!spot.hidden && spot.contains(spotVideo)) return;
    const name = model?.names?.[spotlight] ?? 'Player';
    render(spot, spotVideo, h('span', { class: 'vs-name' }, name), h('button', { type: 'button', class: 'icon-btn', 'aria-label': 'Close the camera view', onclick: () => closeSpotlight() }, icon('close')));
    spot.setAttribute('aria-label', `${name}'s camera`);
    spot.hidden = false;
    spotVideo.play().catch(() => {});
    spot.querySelector('.icon-btn').focus({ preventScroll: true });
  }

  function closeSpotlight() {
    if (!spotlight) return false;
    const player = spotlight;
    spotlight = null;
    paintSpotlight();
    stage.querySelector(`.seat[data-player="${CSS.escape(player)}"] .seat-video`)?.focus({ preventScroll: true });
    return true;
  }

  /** Voice state of a seated player for their plate: null, 'mic' or 'muted'. */
  function voiceOf(player) {
    // Nobody is "live" until the connection is: no mic badges while connecting.
    if (voice?.state !== 'connected') return null;
    if (player === session.id) return voice.mic ? 'mic' : 'muted';
    const peer = voice.peers.get(player);
    return peer ? (peer.mic ? 'mic' : 'muted') : null;
  }

  function paintMenu() {
    menu.hidden = !menuOpen;
    if (!menuOpen) return;
    const m = model;
    const seated = m?.you !== null && m?.you !== undefined;
    const item = (iconName, label, onclick, extra = null) => h('button', { type: 'button', role: 'menuitem', class: 'tmenu-item', onclick }, icon(iconName), h('span', null, label), extra);
    const amountsLabel = { chips: 'Chips', coin: m?.asset?.symbol ?? 'Token', bb: 'Big blinds' }[prefs.amounts];
    const elsewhere = [...others.values()];
    render(
      menu,
      elsewhere.length
        ? [
            h(
              'nav',
              { class: 'tmenu-group', 'aria-label': 'Your other tables' },
              h('p', { class: 'tmenu-label' }, h('span', null, 'Your other tables')),
              elsewhere.map(({ info, turn }) =>
                h('a', { role: 'menuitem', class: `tmenu-item tmenu-table${turn ? ' turn' : ''}`, href: href('table', info.id), 'aria-label': `${info.name}${turn ? ', your turn' : ''}` }, h('span', { class: 'dot', 'aria-hidden': 'true' }), h('span', null, info.name), turn ? h('em', null, 'Your turn') : null),
              ),
            ),
            h('hr'),
          ]
        : null,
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
      voiceOffered(m) ? [voiceGroup(m), h('hr')] : null,
      item('history', 'Hand history', () => {
        closeMenu();
        openHistory();
      }),
      item('cash', 'Show amounts in', () => {
        const order = ['chips', 'coin', 'bb'];
        setPref('amounts', order[(order.indexOf(prefs.amounts) + 1) % order.length]);
      }, h('em', null, amountsLabel)),
      item(prefs.sound ? 'sound' : 'mute', 'Turn sound', () => setPref('sound', !prefs.sound), h('em', null, prefs.sound ? 'On' : 'Off')),
      item('vibrate', 'Vibration', () => setPref('haptics', !prefs.haptics), h('em', null, prefs.haptics ? 'On' : 'Off')),
      item('cards', 'Deck colours', () => setPref('deck', prefs.deck === 'four' ? 'two' : 'four'), h('em', null, prefs.deck === 'four' ? 'Four' : 'Two')),
      item('felt', 'Felt', () => {
        const order = felts();
        setPref('felt', order[(order.indexOf(prefs.felt) + 1) % order.length]);
      }, h('em', null, prefs.felt === 'room' ? roomName() : prefs.felt[0].toUpperCase() + prefs.felt.slice(1))),
      item(document.documentElement.dataset.theme === 'dark' ? 'sun' : 'moon', 'Theme', () => setPref('theme', document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark'), h('em', null, document.documentElement.dataset.theme === 'dark' ? 'Dark' : 'Light')),
    );
  }

  function toggleMenu(event) {
    if (menuOpen) {
      closeMenu(event.detail === 0);
      return;
    }
    menuOpen = true;
    paintMenu();
    paintBar();
    if (event.detail === 0) menu.querySelector('.tmenu-item')?.focus();
  }

  function closeMenu(restoreFocus = menu.contains(document.activeElement)) {
    if (!menuOpen) return;
    menuOpen = false;
    paintMenu();
    paintBar();
    if (restoreFocus) bar.querySelector('.tbar-menu')?.focus();
  }

  /** Seat indices in screen order: the viewer (or seat 0) at the bottom, then clockwise. */
  function seatOrder(m) {
    const all = m.seats.map((_, i) => i);
    const shown = kind === 'cash' ? all : all.filter((i) => m.seats[i]);
    const anchor = m.you ?? (kind === 'cash' ? 0 : shown[0] ?? 0);
    const start = Math.max(0, shown.indexOf(anchor));
    return [...shown.slice(start), ...shown.slice(0, start)];
  }

  /** What the stage paints for the current model. */
  function buildScene() {
    const m = model;
    if (!m) return null;
    const order = seatOrder(m);
    const fmt = (chips) => money(chips, m.asset, { mode: prefs.amounts, bigBlind: m.config.big_blind, compact: true });
    const { bets, collected } = wagers(m);
    const hand = m.hand;
    const showBoard = hand && (hand.board.length || !hand.finished);
    const boardCards = [];
    for (let i = 0; i < 5; i += 1) boardCards.push(hand?.board?.[i] !== undefined ? card(hand.board[i], 'board-card') : cardSlot());
    const winners = hand?.finished ? hand.payouts.map((p, i) => ({ seat: i, amount: p })).filter((x) => x.amount > 0) : [];
    return {
      count: order.length,
      // A new hand number is what makes the stage deal cards instead of patching.
      round: hand ? `${m.handNumber}` : 'none',
      hero: m.you !== null,
      live: Boolean(hand && !hand.finished),
      info: tableInfo(m),
      board: showBoard ? boardCards : null,
      pot: hand && !hand.finished && hand.pot ? h('span', { class: 'pot', title: collected !== hand.pot ? `${fmt(collected)} in the middle` : null }, chipStack(hand.pot), h('small', null, 'Pot'), fmt(hand.pot)) : null,
      result: winners.length ? winnersText(m, winners) : '',
      seat: (k, spot) => seatEl(m, order[k], spot, { winners, fmt, deadline: m.deadline }),
      chips: (k, spot) => {
        const seat = order[k];
        const bet = bets[seat] ?? 0;
        const won = winners.find((x) => x.seat === seat);
        return [
          bet > 0 ? betChips(spot, fmt(bet), bet) : won ? betChips(spot, `+${fmt(won.amount)}`, won.amount, 'bet-won') : null,
          m.button === seat && m.seats[seat] ? dealerButton(spot) : null,
        ];
      },
    };
  }

  function seatEl(m, seat, spot, { winners, fmt, deadline }) {
    const s = m.seats[seat];
    const base = { x: `${spot.x}px`, y: `${spot.y}px`, w: `${spot.w}px`, h: `${spot.h}px` };
    if (!s) {
      if (kind !== 'cash') return null;
      const canSit = m.you === null && session.signedIn && !seatedElsewhere(m);
      return h(
        'button',
        {
          type: 'button',
          class: `seat seat-empty${chosenSeat === seat ? ' chosen' : ''}${spot.hero ? ' hero-spot' : ''}`,
          vars: base,
          'aria-label': canSit ? `Sit at seat ${seat + 1}` : `Seat ${seat + 1} is free`,
          disabled: m.you !== null || Boolean(seatedElsewhere(m)),
          onclick: () => {
            chosenSeat = seat;
            dockMode = null;
            paintStage();
            paintActions(true);
          },
        },
        h('span', { class: 'empty-ring' }, icon('plus')),
        h('span', { class: 'empty-label' }, m.you === null && !seatedElsewhere(m) ? 'Sit here' : 'Open'),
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
    return playerSeat({
      spot,
      id: s.player,
      name,
      stack: fmt(stack),
      stackTitle: `${fmtInt(stack)} chips`,
      label: `${name}${hero ? ' (you)' : ''}, ${fmtInt(stack)} chips${acting ? ', to act' : ''}${tag ? `, ${tag}` : ''}`,
      hero,
      acting,
      folded,
      winner: Boolean(won),
      sittingOut: !inHand && m.handLive,
      showdown,
      cards: holeCards,
      tag,
      handLabel: label,
      timer,
      onOpen: (event) => openPlayer(s.player, name, event.currentTarget, { agent: Boolean(s.agent), seat: `Stack ${fmt(stack)}` }),
      video: voice?.videoFor(s.player) ?? null,
      voice: voiceOf(s.player),
      speaking: speaking.has(s.player),
      onVideo: () => {
        spotlight = s.player;
        paintSpotlight();
      },
      agent: Boolean(s.agent),
    });
  }

  function winnersText(m, winners) {
    const fmt = (c) => money(c, m.asset, { mode: prefs.amounts === 'bb' ? 'chips' : prefs.amounts });
    const parts = winners.map(({ seat, amount }) => {
      const p = playerOf(m, seat);
      const made = m.hand.showdown && p?.hole_cards && m.hand.board.length >= 3 ? ` (${describe(bestHand([...p.hole_cards, ...m.hand.board]))})` : '';
      return `${m.you === seat ? 'You win' : `${nameOf(m, seat) || 'A player who left'} wins`} ${fmt(amount)}${made}`;
    });
    return parts.join(' | ');
  }

  function waitingText(m) {
    const seated = m.seats.filter(Boolean).length;
    if (kind === 'tournament') return tournament?.tournament?.phase === 'finished' ? 'The tournament is over.' : 'Next hand shortly...';
    if (seated < 2) return seated === 0 ? 'Waiting for players. Take a seat to start.' : 'Waiting for one more player...';
    return 'Next hand shortly...';
  }

  // ----- side pane: a player, or the hand history -----
  // An inline pane over the felt (a sheet from the bottom on phones, a column
  // on the right on wide screens), never a modal: the table stays live and
  // the action dock stays usable.

  function openPane(key, build, title, opener, label = title) {
    if (panel?.key === key) return closePanel();
    panel?.destroy();
    const content = build();
    const close = h('button', { type: 'button', class: 'icon-btn', 'aria-label': 'Close panel', onclick: closePanel }, icon('close'));
    const el = h(
      'aside',
      { class: 'pane', 'aria-label': label },
      h('div', { class: 'pane-bar' }, h('strong', null, title), close),
      h('div', { class: 'pane-body', tabindex: '0' }, content.el),
    );
    stage.append(el);
    panel = { key, el, opener, destroy: () => (content.destroy?.(), el.remove()) };
    close.focus({ preventScroll: true });
  }

  function closePanel() {
    if (!panel) return false;
    const { el, opener } = panel;
    const restoreFocus = el.contains(document.activeElement);
    panel.destroy();
    panel = null;
    if (restoreFocus) (opener?.isConnected ? opener : bar.querySelector('.tbar-menu'))?.focus({ preventScroll: true });
    return true;
  }

  function openPlayer(id, name, opener, details = {}) {
    openPane(`player:${id}`, () => playerPanel({ id, name, ...details }), 'Player', opener, `Player: ${name}`);
  }

  let history = null;
  function openHistory() {
    openPane(
      'history',
      () => {
        history = handList({ table: kind === 'cash' ? route.id : undefined, tournament: kind === 'tournament' ? tournamentId : undefined, empty: 'No hands finished here yet.' });
        return { el: history.el, destroy: () => ((history.destroy?.()), (history = null)) };
      },
      kind === 'cash' ? 'Hand history' : 'Tournament hands',
    );
  }

  // ----- action dock -----
  // One fixed height in every state: a status line and one row of controls.
  // Forms float over the felt to preserve its size. Wide and landscape layouts
  // put sizing controls inline instead.

  const FINE_POINTER = window.matchMedia('(pointer: fine)');
  const WIDE = window.matchMedia('(min-width: 1000px) and (min-height: 640px), (orientation: landscape) and (min-width: 560px) and (max-height: 560px)');
  let trayWanted = null; // the tray the player opened: 'raise' | 'amount' | 'join'
  let trayEl = null;
  let trayDef = null;
  let dockKind = '';

  function dockKey(m) {
    if (gone) return 'gone';
    if (!m) return 'loading';
    const seated = m.you !== null;
    if (!seated) return `out:${session.signedIn}:${seatedElsewhere(m)?.id ?? ''}:${chosenSeat}:${JSON.stringify(m.buyIn)}:${account.value ? account.balance(m.asset?.id) : '-'}:${tournamentPlace()}:${m.seats.filter((x) => !x).length}:${m.handLive}`;
    if (dockMode === 'topup') return `topup:${m.seats[m.you]?.stack}:${account.value ? account.balance(m.asset?.id) : '-'}`;
    if (myTurn(m)) return `turn:${m.revision}`;
    const p = playerOf(m, m.you);
    const s = m.seats[m.you];
    const live = m.hand && !m.hand.finished && s?.in_hand && p && !p.folded && !p.all_in;
    return `wait:${live ? `${m.handNumber}:${m.hand.street}:${m.hand.current_bet}:${p.street_bet}:${m.hand.actor}` : `idle:${m.handLive}:${p?.folded}:${p?.all_in}`}:${s?.leaving}:${s?.stack === 0}:${preAction ? JSON.stringify(preAction) : ''}`;
  }

  function paintActions(force = false) {
    const state = dockKey(model);
    const key = `${WIDE.matches ? 'wide' : 'narrow'}|${state}`;
    if (!force && actions.dataset.key === key) return;
    const kindNow = state.split(':')[0];
    if (kindNow !== dockKind) trayWanted = null;
    dockKind = kindNow;
    actions.dataset.key = key;
    actions.className = 'actions';
    const m = model;
    if (gone) return dock({ status: status('info', m ? 'This table has closed.' : 'There is no table here.'), row: [h('a', { class: 'btn btn-primary', href: back }, kind === 'cash' ? 'Back to the lobby' : 'Back to the tournament')] });
    if (!m) return dock({ status: [h('span', { class: 'spinner' }), h('span', null, 'Opening the table...')], row: skeletonRow() });
    if (m.you === null) return paintOutside(m);
    if (dockMode === 'topup') return paintTopUp(m);
    if (myTurn(m)) return paintTurn(m);
    return paintWaiting(m);
  }

  const status = (iconName, text) => [icon(iconName), h('span', null, text)];
  const skeletonRow = () => [sk('btn', 'act-sk'), sk('btn', 'act-sk'), sk('btn', 'act-sk')];

  /** Renders the dock: status line, optional inline side (wide screens) and one row. */
  function dock({ status: statusLine, meta = null, row, side = null, tray = null }) {
    trayEl = null;
    trayDef = null;
    const body = h('div', { class: `act-body${side ? ' has-side' : ''}` }, side ? h('div', { class: 'act-side' }, side) : null, h('div', { class: 'act-row' }, row));
    render(actions, h('div', { class: 'act-head' }, h('span', { class: 'act-status' }, statusLine), meta ? h('span', { class: 'act-meta' }, meta) : null), body);
    actions.classList.remove('tray-open');
    if (tray && trayWanted === tray.id) openTray(tray);
  }

  function openTray(def) {
    trayEl?.remove();
    trayWanted = def.id;
    trayDef = def;
    trayEl = h(
      'section',
      { class: 'act-tray', 'aria-label': def.title },
      h('div', { class: 'tray-head' }, h('strong', null, def.title), h('button', { type: 'button', class: 'icon-btn', 'aria-label': 'Close', onclick: () => closeTray() }, icon('close'))),
      def.content,
    );
    actions.append(trayEl);
    actions.classList.add('tray-open');
    def.onToggle?.(true);
  }

  function closeTray() {
    if (!trayEl) return false;
    const def = trayDef;
    trayEl.remove();
    trayEl = null;
    trayDef = null;
    trayWanted = null;
    actions.classList.remove('tray-open');
    def?.onToggle?.(false);
    return true;
  }

  const toggleTray = (def) => (trayWanted === def.id && trayEl ? closeTray() : openTray(def));

  /** A button's two lines: what it does and, under it, the amount. */
  const actLabel = (verb, amount = null) => [h('span', { class: 'act-verb' }, verb), amount === null ? null : h('b', { class: 'act-amt' }, amount)];

  /**
   * The main action with its amount, and beside it (narrow screens) a caret
   * that opens the sizing tray. One tap plays the amount shown, so the common
   * size (the minimum raise, the usual buy-in) never needs the tray.
   * `label(value)` gives the main button's lines for an amount.
   */
  function splitAction({ main, tray, label, value, wide }) {
    const set = (v) => render(main, label(v));
    set(value);
    if (wide) return { el: main, set };
    const caret = h('button', { type: 'button', class: 'btn act-caret', 'aria-label': `${tray.title}: choose the amount`, 'aria-expanded': String(trayWanted === tray.id), onclick: () => toggleTray(tray) }, icon('down'));
    const onToggle = tray.onToggle;
    tray.onToggle = (open) => {
      caret.setAttribute('aria-expanded', String(open));
      onToggle?.(open);
    };
    return { el: h('div', { class: `act-split${main.classList.contains('btn-primary') ? ' is-primary' : ''}`, role: 'group', 'aria-label': tray.title }, main, caret), set };
  }

  /** The viewer's seat at another table of this cash game: one seat per game, so they cannot sit here too. */
  function seatedElsewhere(m) {
    if (kind !== 'cash' || m.you !== null || !session.signedIn) return null;
    return account.value?.me?.games?.tables?.find((t) => t.game === m.game && t.id !== m.id) ?? null;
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
        return dock({
          status: [icon('trophy'), h('span', null, h('strong', null, `You finished ${ordinal(entrant.place)}`))],
          meta: standing?.prize ? `Won ${money(standing.prize, m.asset, { mode: 'coin' })}` : null,
          row: [h('a', { class: 'btn btn-primary', href: back }, icon('trophy'), 'Tournament results')],
        });
      }
      return dock({ status: status('eye', m.handLive ? 'You are watching this table' : waitingText(m)), row: [h('a', { class: 'btn btn-ghost', href: back }, icon('back'), 'Tournament lobby')] });
    }
    const free = m.seats.filter((x) => !x).length;
    const lobby = () => h('a', { class: 'btn btn-ghost act-icon', href: back, 'aria-label': 'Back to the lobby', title: 'Lobby' }, icon('back'), h('span', null, 'Lobby'));
    if (!session.signedIn) {
      const join = { id: 'join', title: 'Join to play', content: joinPanel({ intro: 'Pick a table name to take a seat. No e-mail, no password.', onReady: () => (closeTray(), paintActions(true)) }) };
      return dock({
        status: status('eye', m.handLive ? 'You are watching' : waitingText(m)),
        meta: free ? `${free} ${free === 1 ? 'seat' : 'seats'} open` : 'Table full',
        row: [lobby(), h('button', { type: 'button', class: 'btn btn-primary grow', onclick: () => toggleTray(join) }, icon('seat'), 'Join to play')],
        tray: join,
      });
    }
    const elsewhere = seatedElsewhere(m);
    if (elsewhere) {
      return dock({
        status: status('seat', `You play this game at ${elsewhere.name}`),
        meta: 'One seat per game',
        row: [lobby(), h('a', { class: 'btn btn-primary grow', href: href('table', elsewhere.id) }, icon('seat'), h('span', null, 'Go to your table'))],
      });
    }
    if (!free) return dock({ status: status('users', 'This table is full.'), row: [lobby(), h('a', { class: 'btn btn-primary grow', href: back }, 'Find another table')] });
    if (!account.value) return dock({ status: [h('span', { class: 'spinner' }), h('span', null, 'Loading your balance...')], row: skeletonRow() });
    const range = m.buyIn ?? { min: m.config.min_buy_in, max: m.config.max_buy_in };
    const balance = account.balance(m.asset?.id);
    const max = Math.min(range.max, balance);
    if (max < range.min) {
      return dock({
        status: status('info', `The buy-in starts at ${money(range.min, m.asset, { mode: 'coin' })}.`),
        meta: `Balance ${money(balance, m.asset, { mode: 'coin' })}`,
        row: [lobby(), m.asset?.unit ? h('a', { class: 'btn btn-primary grow', href: `${href('cashier', 'deposit')}?asset=${encodeURIComponent(m.asset.id)}` }, icon('down_arrow'), `Deposit ${m.asset.symbol}`) : null],
      });
    }
    const wide = WIDE.matches;
    const bb = m.config.big_blind;
    const start = Math.min(max, Math.max(range.min, bb * 100));
    const def = { id: 'amount', title: range.min > m.config.min_buy_in ? 'Buy-in (at least what you left with)' : 'Buy-in', content: null };
    let split = null;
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
      onChange: (v) => split?.set(v),
    });
    def.content = control.el;
    const sit = h('button', { type: 'button', class: 'btn btn-primary act-main' });
    split = splitAction({ main: sit, tray: def, wide, value: control.value, label: (v) => actLabel(chosenSeat === null ? 'Sit down' : `Sit at seat ${chosenSeat + 1}`, `Buy in ${money(v, m.asset, { mode: 'coin' })}`) });
    sit.addEventListener('click', () =>
      busy(sit, async () => {
        try {
          const view = await api.post(`/v1/tables/${m.id}/join`, { buy_in: control.value, seat: chosenSeat ?? undefined });
          chosenSeat = null;
          closeTray();
          feed.offer(view);
          refreshAccount();
        } catch (error) {
          if (error.code === 'seat_unavailable') chosenSeat = null;
          // Seated at this game from another tab or device: the account update leads there.
          if (error.code === 'already_seated') refreshAccount();
          throw error;
        }
      }),
    );
    return dock({
      status: status('seat', chosenSeat !== null ? `Seat ${chosenSeat + 1}: buy in to sit down` : m.handLive ? 'Pick a seat, or sit anywhere' : waitingText(m)),
      meta: `Balance ${money(balance, m.asset, { mode: 'coin' })}`,
      side: wide ? control.el : null,
      row: [split.el],
      tray: wide ? null : def,
    });
  }

  function paintTopUp(m) {
    const s = m.seats[m.you];
    const balance = account.balance(m.asset?.id);
    const minAdd = Math.max(1, m.config.min_buy_in - s.stack);
    const maxAdd = Math.min(m.config.max_buy_in - s.stack, balance);
    const cancel = h('button', { type: 'button', class: 'btn btn-ghost act-icon', 'aria-label': 'Cancel the top-up', title: 'Cancel', onclick: () => ((dockMode = null), paintActions(true)) }, icon('close'), h('span', null, 'Cancel'));
    const meta = `Stack ${fmtInt(s.stack)} | Balance ${money(balance, m.asset, { mode: 'coin' })}`;
    if (maxAdd < minAdd) {
      return dock({ status: status('info', s.stack >= m.config.max_buy_in ? 'Your stack is at the table maximum.' : 'Not enough balance to top up.'), meta, row: [cancel] });
    }
    const wide = WIDE.matches;
    const def = { id: 'amount', title: 'Top up', content: null };
    let split = null;
    const control = amountControl({ min: minAdd, max: maxAdd, value: maxAdd, asset: m.asset, label: 'Top up', presets: [{ label: 'Min', value: minAdd }, { label: 'To max', value: maxAdd }], onChange: (v) => split?.set(v) });
    def.content = control.el;
    const add = h('button', { type: 'button', class: 'btn btn-primary act-main' });
    split = splitAction({ main: add, tray: def, wide, value: control.value, label: (v) => actLabel('Add chips', fmtInt(v)) });
    add.addEventListener('click', () =>
      busy(add, async () => {
        const view = await api.post(`/v1/tables/${m.id}/rebuy`, { chips: control.value });
        dockMode = null;
        closeTray();
        feed.offer(view);
        refreshAccount();
        paintActions(true);
        toast('Chips added. They play from the next hand.', { kind: 'success' });
      }),
    );
    return dock({ status: status('topup', 'Top up your stack'), meta, side: wide ? control.el : null, row: [cancel, split.el], tray: wide ? null : def });
  }

  function paintTurn(m) {
    const legal = m.hand.legal;
    const p = playerOf(m, m.you);
    const fmt = (c) => money(c, m.asset, { mode: prefs.amounts, bigBlind: m.config.big_blind });
    const potAfterCall = m.hand.pot + (legal.to_call ?? 0);
    const canRaise = legal.min_raise_to !== null && legal.min_raise_to !== undefined && legal.max_raise_to >= legal.min_raise_to;
    const opening = m.hand.current_bet === 0;
    const wide = WIDE.matches;
    const kbd = (key) => (wide ? h('kbd', null, key) : null);
    const fold = h('button', { type: 'button', class: 'btn act-fold', 'aria-keyshortcuts': 'F', onclick: () => send({ type: 'fold' }) }, actLabel('Fold'), kbd('F'));
    const passive = legal.can_check
      ? h('button', { type: 'button', class: 'btn act-call', 'aria-keyshortcuts': 'C', onclick: () => send({ type: 'check' }) }, actLabel('Check'), kbd('C'))
      : legal.can_call
        ? h('button', { type: 'button', class: 'btn act-call', 'aria-keyshortcuts': 'C', onclick: () => send({ type: 'call' }) }, actLabel('Call', fmt(Math.min(legal.to_call, p.stack))), kbd('C'))
        : null;
    let raise = null;
    let side = null;
    let tray = null;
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
      const main = h('button', { type: 'button', class: 'btn btn-primary act-raise', 'aria-keyshortcuts': 'R' });
      let split = null;
      const sizing = amountControl({ min: legal.min_raise_to, max: legal.max_raise_to, value: legal.min_raise_to, asset: m.asset, label: opening ? 'Bet size' : 'Raise to', presets, onChange: (v) => split?.set(v) });
      tray = { id: 'raise', title: opening ? 'Bet size' : 'Raise to', content: sizing.el };
      // The button always plays the amount it shows: the minimum until the player sizes it.
      const label = (v) => [...actLabel(v >= legal.max_raise_to ? 'All-in' : opening ? 'Bet' : 'Raise to', fmt(v)), kbd('R')];
      split = splitAction({ main, tray, wide, value: sizing.value, label });
      if (wide) side = sizing.el;
      main.addEventListener('click', () => {
        const to = sizing.value;
        send(to >= legal.max_raise_to && legal.all_in_to === legal.max_raise_to ? { type: 'all_in' } : { type: 'raise', to });
      });
      raise = split.el;
    } else if (legal.all_in_to && !legal.can_call) {
      raise = h('button', { type: 'button', class: 'btn btn-primary act-raise', 'aria-keyshortcuts': 'R', onclick: () => send({ type: 'all_in' }) }, actLabel('All-in', fmt(legal.all_in_to)), kbd('R'));
    }
    const toCall = legal.can_call ? Math.min(legal.to_call, p.stack) : 0;
    dock({
      status: [h('span', null, h('strong', null, 'Your turn'), ` | ${STREETS[m.hand.street] ?? ''}${toCall ? ` | ${fmt(toCall)} to call` : ''}`)],
      meta: ['Pot ', h('strong', null, fmt(m.hand.pot))],
      side,
      row: [fold, passive, raise],
      tray: wide ? null : tray,
    });
    actions.classList.add('turn');
    actions.prepend(h('div', { class: 'turn-clock', 'aria-hidden': 'true' }, h('span', { class: 'turn-bar' })));
    // Focus Check or Call, not Fold, when the player uses a keyboard.
    if (FINE_POINTER.matches) actions.querySelector('.act-call')?.focus({ preventScroll: true });
  }

  function paintWaiting(m) {
    const s = m.seats[m.you];
    const p = playerOf(m, m.you);
    const live = m.hand && !m.hand.finished && s?.in_hand && p && !p.folded && !p.all_in;
    const fmt = (c) => money(c, m.asset, { mode: prefs.amounts, bigBlind: m.config.big_blind });
    const stack = `Stack ${fmt(live || (p && s?.in_hand) ? p.stack : s?.stack ?? 0)}`;
    const topUp = (primary) => h('button', { type: 'button', class: `btn ${primary ? 'btn-primary grow' : 'btn-ghost act-icon'}`, 'aria-label': primary ? null : 'Top up chips', title: primary ? null : 'Top up', onclick: () => ((dockMode = 'topup'), paintActions(true)) }, icon('topup'), h('span', null, 'Top up'));
    if (s?.leaving) {
      return dock({ status: status('leave', 'You leave the table when this hand ends.'), meta: stack, row: [h('a', { class: 'btn btn-ghost', href: back }, icon('back'), 'Lobby')] });
    }
    if (kind === 'cash' && s && s.stack === 0 && !(p && s.in_hand && !p.folded)) {
      return dock({ status: status('topup', 'Out of chips. Top up to keep playing.'), row: [leaveButton(), topUp(true)] });
    }
    if (!live) {
      const note = !m.handLive ? waitingText(m) : m.hand?.finished ? 'Next hand shortly...' : p?.folded ? 'Folded. Waiting for the next hand.' : p?.all_in ? 'All-in. Good luck!' : 'You are dealt in from the next hand.';
      return dock({
        status: status(p?.all_in && m.handLive ? 'bolt' : 'clock', note),
        meta: stack,
        row: kind === 'cash' ? [leaveButton(), topUp(false)] : [h('a', { class: 'btn btn-ghost', href: back }, icon('trophy'), 'Tournament lobby')],
      });
    }
    // Pre-actions: decided now, played the moment the turn comes.
    const toCall = Math.max(0, m.hand.current_bet - p.street_bet);
    const options = toCall === 0
      ? [
          { key: 'check_fold', label: 'Check/Fold' },
          { key: 'check', label: 'Check' },
          { key: 'call_any', label: 'Call any' },
        ]
      : [
          { key: 'fold', label: 'Fold' },
          { key: `call:${toCall}`, label: `Call ${fmt(Math.min(toCall, p.stack))}` },
          { key: 'call_any', label: 'Call any' },
        ];
    const chosen = preAction ? (preAction.call ? `call:${preAction.call}` : preAction.kind) : null;
    dock({
      status: [icon('clock'), h('span', null, `${STREETS[m.hand.street] ?? ''} | ${nameOf(m, m.hand.actor) || 'The next player'} to act`)],
      meta: stack,
      row: options.map((o) =>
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
          h('span', null, o.label),
        ),
      ),
    });
    actions.querySelector('.act-row')?.setAttribute('aria-label', 'Act in advance');
  }

  function leaveButton() {
    const button = confirmButton({ label: 'Leave', confirmLabel: 'Tap again to leave', iconName: 'leave', className: 'btn-ghost act-icon', onConfirm: () => leave() });
    button.setAttribute('aria-label', 'Leave the table');
    button.title = 'Leave';
    return button;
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
    rafId = requestAnimationFrame(tick);
  }

  // ----- data -----

  function apply(view) {
    if (!view) {
      gone = true;
      voice?.leave();
      // Never opened: say so where the felt would be instead of showing it loading.
      if (!model) {
        render(stageView.center, emptyState({ iconName: 'search', title: kind === 'cash' ? 'Table not found' : 'Tournament table not found', text: 'It has closed, or the link is wrong.' }));
        setMeta({ title: 'Table not found', noindex: true });
      }
      paintBar();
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
    if (voice?.active && !voiceAllowed(model)) voice.leave();
    if (voiceCarry?.tournament === tournamentId && voiceAllowed(model)) {
      const { mic, cam } = voiceCarry;
      voiceCarry = null;
      const v = voiceRoom();
      v.join()
        .then(() => Promise.all([mic && v.setMic(true), cam && v.setCam(true)]))
        .catch((error) => toast(error.message, { kind: 'error' }));
    }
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
    if (!prev || prev.name !== model.name) setMeta({ title: model.name, description: `${model.name}: No-Limit Hold'em, ${money(model.config.small_blind, model.asset)}/${money(model.config.big_blind, model.asset)} blinds. Watch live or take a seat.`, path: route.canonical });
    if (history && prev?.lastHand !== model.lastHand) history.reload();
    paintBar();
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
          if (voice?.active) voiceCarry = { tournament: tournamentId, mic: voice.mic, cam: voice.cam };
          go(href('tournament', tournamentId, 'table', t.your_table), { replace: true });
          return;
        }
        if (model) {
          model = normalize(kind, feed.value, tournament);
          paintBar();
          paintStage();
        }
        paintActions();
      }),
    );
  }

  // The viewer's other cash tables: listed in the menu, whose button shows a
  // badge while it is their turn at one of them.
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
          paintOthers();
        }
      });
      others.set(t.id, entry);
    }
    paintOthers();
  }
  function paintOthers() {
    paintBar();
    if (menuOpen) paintMenu();
  }
  if (kind === 'cash') {
    releases.push(account.changed.on(syncOthers));
    syncOthers();
  }

  // Balances and seats elsewhere decide the dock and whether empty seats can be taken.
  releases.push(account.changed.on(() => (paintActions(), paintStage())));
  releases.push(roomChanged.on(() => paintBar()));
  releases.push(sessionChanged.on(() => paintActions(true)));
  // A note's colour shows on the seat at once.
  releases.push(notesChanged.on(paintStage));
  releases.push(prefsChanged.on(() => (paintStage(), paintActions(true), paintMenu())));
  // Rotating a phone or resizing a window can move sizing between the tray and the dock.
  const onWide = () => paintActions(true);
  WIDE.addEventListener('change', onWide);
  releases.push(() => WIDE.removeEventListener('change', onWide));


  function onKey(event) {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (panel?.el.contains(event.target)) {
      if (event.key === 'Escape') closePanel();
      return;
    }
    if (event.target.closest?.('input, textarea')) return;
    if (event.key === 'Escape') return closeSpotlight() || closeTray() || closePanel() || closeMenu();
    if (!model || !myTurn(model)) return;
    const key = event.key.toLowerCase();
    const pick = { f: '.act-fold', c: '.act-call', r: '.act-raise' }[key];
    if (pick) {
      event.preventDefault();
      actions.querySelector(pick)?.click();
    }
  }
  function onOutside(event) {
    if (menuOpen && !menu.contains(event.target) && !event.target.closest('.tbar-menu')) closeMenu(false);
  }
  document.addEventListener('keydown', onKey);
  document.addEventListener('pointerdown', onOutside);

  if (!model) render(stageView.center, h('div', { class: 'stage-skeleton', role: 'status', 'aria-label': 'Opening the table' }, sk('circle', 'sk-felt'), h('div', { class: 'sk-board' }, Array.from({ length: 5 }, () => sk('box')))));
  paintBar();
  paintActions();
  rafId = requestAnimationFrame(tick);

  return {
    destroy() {
      for (const release of releases) release();
      for (const entry of others.values()) entry.release();
      stageView.destroy();
      panel?.destroy();
      cancelAnimationFrame(rafId);
      voice?.destroy();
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
