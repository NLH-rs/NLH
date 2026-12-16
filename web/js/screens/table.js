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
import { assetLabel, fmtInt, money } from '../core/format.js';
import { felts, prefs, prefsChanged, setPref } from '../core/prefs.js';
import { go, href } from '../core/router.js';
import { hasMessage, listFormat, t } from '../core/i18n.js';
import { setMeta } from '../core/meta.js';
import { notesChanged } from '../core/players.js';
import { session, sessionChanged } from '../core/session.js';
import { account, assetById, refreshAccount, tableFeed, tournamentFeed, tournamentTableFeed } from '../core/store.js';
import { preActionType, raisePresets, shoveOnly } from '../poker/betting.js';
import { card, cardSlot } from '../poker/cards.js';
import { seatOrder } from '../poker/geometry.js';
import { handLabel } from '../poker/handrank.js';
import { boardMark, buildResult, describePhase, handFull, holeMark, lastPhase, plateResult, runSequence, schedule, stateAt } from '../poker/showdown.js';
import { roomName } from '../ui/brand.js';
import { button, iconButton, setButton } from '../ui/button.js';
import { amountControl, busy, confirmButton, emptyState, fail, sk, toast } from '../ui/components.js';
import { hurry, yourTurn } from '../ui/feedback.js';
import { icon } from '../ui/icons.js';
import { inviteButton } from '../ui/invite.js';
import { openDeposit } from './cashier.js';
import { joinPanel } from '../ui/join.js';
import { handList } from '../ui/hands.js';
import { playerPanel } from '../ui/playerpanel.js';
import { playerSeat } from '../ui/seat.js';
import { room, roomChanged } from '../core/room.js';
import { VoiceRoom, voiceSupported } from '../rtc/voice.js';
import { betChips, chipStack, createStage, dealerButton } from '../ui/stage.js';


// ----- model ---------------------------------------------------------------------------

/**
 * The finished hand as the showdown shows it, from the server's `pots`
 * (and, for a table that predates them, from `payouts`). Null while it is live.
 */
function resultOf(hand) {
  if (!hand?.finished) return null;
  const shown = new Map();
  hand.players.forEach((p, seat) => {
    if (p?.hand) shown.set(seat, { hand: p.hand, best: p.best ?? null });
  });
  let pots = hand.pots ?? [];
  if (!pots.some((pot) => pot.winners?.length)) {
    const winners = hand.payouts.map((amount, seat) => ({ seat, amount })).filter((w) => w.amount > 0);
    pots = winners.length ? [{ amount: winners.reduce((sum, w) => sum + w.amount, 0), winners }] : [];
  }
  return buildResult({ showdown: hand.showdown && shown.size > 0, shown, pots });
}

/** One shape for cash and tournament table views. */
function normalize(kind, view, tournament) {
  const tbl = view.table;
  const hand = tbl.hand ?? null;
  const config =
    kind === 'cash'
      ? tbl.config
      : { small_blind: hand?.small_blind ?? tournament?.tournament?.blind_level?.small_blind ?? 0, big_blind: hand?.big_blind ?? tournament?.tournament?.blind_level?.big_blind ?? 0, seats: tbl.seats.length };
  return {
    kind,
    id: view.id,
    name: kind === 'cash' ? view.name : t('table.tournamentTable', { name: tournament?.name ?? t('table.tournament'), number: tbl.id + 1 }),
    asset: assetById(kind === 'cash' ? view.asset : tournament?.asset),
    revision: view.revision,
    lastHand: view.last_hand ?? null,
    deadline: view.turn_deadline ?? null,
    names: view.names ?? {},
    seats: tbl.seats,
    you: tbl.you ?? null,
    button: tbl.button ?? hand?.button ?? null,
    hand,
    result: resultOf(hand),
    handLive: Boolean(tbl.hand_live),
    handNumber: tbl.hand_number ?? 0,
    turnStartedAt: tbl.turn_started_at ?? null,
    handEndedAt: tbl.hand_ended_at ?? null,
    config,
    buyIn: kind === 'cash' ? view.buy_in ?? null : null,
    game: kind === 'cash' ? view.game : null,
  };
}

// The voice chat follows a player whom the tournament moves to another table:
// what they had on is restored there (the browser keeps the permission).
let voiceCarry = null; // { tournament, mic, cam }

// The last table's shape. The placeholder felt of the next one opens with it,
// so the seats stand where they will be once the table arrives.
const lastShape = { count: 6, hero: false };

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
  const s = occupant(m, seat);
  return s ? m.names[s.player] ?? s.name ?? t('common.player') : '';
};

// The server drops a player who lost their last chips from `seats` as the hand
// ends, but the finished hand still shows their cards. The seat is drawn from
// what was seen of it earlier in the hand (who sat there), for as long as that hand is on show.
const roster = new Map(); // seat -> { player, name }
let rosterKey = null;
function noteRoster(m) {
  if (rosterKey !== `${m.id}:${m.handNumber}`) roster.clear();
  rosterKey = `${m.id}:${m.handNumber}`;
  m.seats.forEach((s, seat) => {
    if (s) roster.set(seat, { player: s.player, name: m.names[s.player] });
  });
}

/** The player in `seat`: its entry, or for a player gone as the hand ended, a stand-in. */
function occupant(m, seat) {
  const s = m.seats[seat];
  if (s) return s;
  if (!m.hand?.finished || !playerOf(m, seat)?.occupied) return null;
  const was = roster.get(seat);
  return { player: was?.player ?? `gone:${seat}`, name: was?.name, stack: 0, in_hand: false, gone: true };
}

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
    if (p.folded && !before.folded) out.set(seat, 'fold');
    else if (p.all_in && !before.all_in) out.set(seat, 'allin');
    else if (sameStreet && p.street_bet > before.street_bet) {
      out.set(seat, before.street_bet === 0 && prev.hand.current_bet === 0 ? 'bet' : p.street_bet > prev.hand.current_bet ? 'raise' : 'call');
    } else if (sameStreet && prev.hand.actor === seat && next.hand.actor !== seat && p.street_bet === before.street_bet) out.set(seat, 'check');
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
  let showdown = null; // the finished hand on show: { key, phase, stop }, see syncShowdown

  const bar = h('header', { class: 'tbar tbar-float' });
  const heading = h('h1', { class: 'sr-only' }, t('table.label'));
  // The corner buttons are 40px with an 8px margin: keep seats from under them.
  const stageView = createStage({ scene: () => buildScene(), label: t('table.label'), corners: 52 });
  const stage = stageView.el;
  const spotVideo = h('video', { class: 'seat-video-el', autoplay: true, playsinline: true, 'aria-hidden': 'true', onclick: () => closeSpotlight() });
  spotVideo.muted = true;
  const spot = h('div', { class: 'video-spotlight', hidden: true, role: 'dialog', 'aria-label': t('table.camera') });
  stage.append(spot);
  const paintStage = () => {
    stageView.paint();
    paintSpotlight();
    // A moved <video> can pause; keep the camera tiles in view playing (the room pauses hidden ones).
    for (const video of stage.querySelectorAll('video')) if (video.paused && video.srcObject && (voice?.wantsPlayback(video) ?? !document.hidden)) video.play().catch(() => {});
  };
  const actions = h('footer', { class: 'actions', 'aria-label': t('table.actions') });
  const menu = h('div', { class: 'tmenu', hidden: true, role: 'menu' });
  const announcer = h('p', { class: 'sr-only', 'aria-live': 'assertive' });
  // Who won what, in whole sentences, as the showdown steps through the pots.
  const resultNote = h('p', { class: 'sr-only', role: 'status', 'aria-live': 'polite' });
  const screen = h('div', { class: 'table-screen' }, heading, stage, bar, actions, menu, announcer, resultNote);
  render(root, screen);

  // ----- rendering -----

  /** The table's short line on the felt: its name and size (a tournament: the table and the blinds). */
  function tableInfo(m) {
    if (!m) return null;
    if (kind === 'cash') return t('table.info', { name: m.name, size: m.config.seats === 2 ? t('table.headsUp') : t('table.max', { count: m.config.seats }) });
    return t('table.tourneyInfo', { table: tableNo + 1, blinds: `${fmtInt(m.config.small_blind)}/${fmtInt(m.config.big_blind)}` });
  }

  /** The corner buttons over the felt: back, and the menu with what is going on behind it. */
  function paintBar() {
    const m = model;
    const turnElsewhere = [...others.values()].some((entry) => entry.turn);
    const live = voice?.state === 'connected';
    const badge = turnElsewhere ? 'turn' : live ? 'voice' : voice?.active ? 'voice-wait' : '';
    const label = turnElsewhere ? t('table.menuTurn') : live ? t('table.menuVoice') : t('table.menu');
    const info = tableInfo(m);
    heading.textContent = info ?? t('table.label');
    stage.setAttribute('aria-label', m ? t('table.labelNamed', { name: m.name }) : t('table.label'));
    stage.classList.toggle('stage-gone', !m && gone);
    if (m) stage.removeAttribute('aria-busy');
    else if (!gone) stage.setAttribute('aria-busy', 'true');
    render(
      bar,
      button({ href: back, icon: 'back', label: kind === 'cash' ? t('common.backToLobby') : t('table.backToTournament'), iconOnly: true, variant: 'secondary', class: 'tbar-back' }),
      iconButton({ icon: 'more', label, variant: 'secondary', class: 'tbar-menu', 'aria-haspopup': 'menu', 'aria-expanded': String(menuOpen), onclick: toggleMenu }, badge ? h('span', { class: `tbar-badge is-${badge}`, 'aria-hidden': 'true' }) : null),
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
      if (voice.state === 'connecting' && voice.reconnecting && shown === 'connected') toast(t('table.voice.reconnecting'));
      // Nobody else listening is the usual reason "they cannot hear me": say so once per join.
      if (voice.state === 'connected' && shown !== 'connected') {
        const joined = voice;
        setTimeout(() => {
          if (joined === voice && joined.state === 'connected' && !joined.peers.size) toast(t('table.voice.nobody'));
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
      return h('div', { class: 'tmenu-group' }, h('p', { class: 'tmenu-note' }, icon('headphones'), h('span', null, t('table.voice.takeSeat'))));
    }
    const v = voice;
    const on = Boolean(v?.active);
    const pending = v?.state === 'connecting';
    const live = v?.state === 'connected';
    const peers = live ? v.peers.size : 0;
    const state = !on ? t('table.voice.off') : pending ? (v.reconnecting ? t('table.voice.reconnectingState') : t('table.voice.connecting')) : peers ? t('table.voice.others', { count: peers }) : t('table.voice.nobodyYet');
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
      { class: 'tmenu-group', role: 'group', 'aria-label': t('table.voice.group') },
      h('p', { class: 'tmenu-label' }, h('span', null, t('table.voice.title')), h('em', null, state)),
      h(
        'div',
        { class: 'tmenu-toggles' },
        toggle('listen', on, 'headphones', 'headphones', on ? t('table.voice.leave') : t('table.voice.join'), on ? t('table.voice.leaveLabel') : t('table.voice.joinLabel')),
        toggle('mic', Boolean(v?.mic), 'mic', 'mic_off', t('table.voice.mic'), v?.mic ? t('table.voice.micOff') : t('table.voice.micOn')),
        toggle('cam', Boolean(v?.cam), 'cam', 'cam_off', t('table.voice.camera'), v?.cam ? t('table.voice.camOff') : t('table.voice.camOn')),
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
    const name = model?.names?.[spotlight] ?? t('common.player');
    render(spot, spotVideo, h('span', { class: 'vs-name' }, name), iconButton({ icon: 'close', label: t('table.voice.closeCamera'), variant: 'secondary', onclick: () => closeSpotlight() }));
    spot.setAttribute('aria-label', t('table.voice.cameraOf', { name }));
    spot.hidden = false;
    spotVideo.play().catch(() => {});
    spot.querySelector('.btn-icon').focus({ preventScroll: true });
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
    const amountsLabel = prefs.amounts === 'coin' ? m?.asset?.symbol ?? t('pref.amounts.coin') : t(`pref.amounts.${prefs.amounts}`);
    const elsewhere = [...others.values()];
    render(
      menu,
      h('div', { class: 'tmenu-title' }, h('strong', null, m?.name ?? roomName()), inviteButton(location.pathname)),
      elsewhere.length
        ? [
            h(
              'nav',
              { class: 'tmenu-group', 'aria-label': t('table.others') },
              h('p', { class: 'tmenu-label' }, h('span', null, t('table.others'))),
              elsewhere.map(({ info, turn }) =>
                h('a', { role: 'menuitem', class: `tmenu-item tmenu-table${turn ? ' turn' : ''}`, href: href('table', info.id), 'aria-label': turn ? t('table.otherTurn', { name: info.name }) : info.name }, h('span', { class: 'dot', 'aria-hidden': 'true' }), h('span', null, info.name), turn ? h('em', null, t('table.yourTurn')) : null),
              ),
            ),
            h('hr'),
          ]
        : null,
      kind === 'cash' && seated
        ? [
            item('topup', t('table.topUpChips'), () => {
              dockMode = 'topup';
              closeMenu();
              paintActions(true);
            }),
            item('leave', t('table.leaveTable'), () => {
              closeMenu();
              leave();
            }),
            h('hr'),
          ]
        : null,
      voiceOffered(m) ? [voiceGroup(m), h('hr')] : null,
      item('history', t('table.handHistory'), () => {
        closeMenu();
        openHistory();
      }),
      item('cash', t('pref.amounts.label'), () => {
        const order = ['chips', 'coin', 'bb'];
        setPref('amounts', order[(order.indexOf(prefs.amounts) + 1) % order.length]);
      }, h('em', null, amountsLabel)),
      item(prefs.sound ? 'sound' : 'mute', t('table.sound'), () => setPref('sound', !prefs.sound), h('em', null, prefs.sound ? t('table.on') : t('table.off'))),
      item('vibrate', t('table.vibration'), () => setPref('haptics', !prefs.haptics), h('em', null, prefs.haptics ? t('table.on') : t('table.off'))),
      item('eye', t('pref.handHints'), () => setPref('handHints', !prefs.handHints), h('em', null, prefs.handHints ? t('table.on') : t('table.off'))),
      item('cards', t('pref.deck.label'), () => setPref('deck', prefs.deck === 'four' ? 'two' : 'four'), h('em', null, prefs.deck === 'four' ? t('table.deckFour') : t('table.deckTwo'))),
      item('felt', t('pref.felt'), () => {
        const order = felts();
        setPref('felt', order[(order.indexOf(prefs.felt) + 1) % order.length]);
      }, h('em', null, prefs.felt === 'room' ? roomName() : hasMessage(`pref.felt.${prefs.felt}`) ? t(`pref.felt.${prefs.felt}`) : prefs.felt)),
      item(document.documentElement.dataset.theme === 'dark' ? 'sun' : 'moon', t('pref.theme'), () => setPref('theme', document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark'), h('em', null, document.documentElement.dataset.theme === 'dark' ? t('pref.theme.dark') : t('pref.theme.light'))),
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

  /** What the stage paints for the current model. */
  function buildScene() {
    const m = model;
    // A table that does not exist shows its message on a bare stage.
    if (!m && gone) return null;
    if (!m) return skeletonScene();
    const all = m.seats.map((_, i) => i);
    const shown = kind === 'cash' ? all : all.filter((i) => occupant(m, i));
    const { order, hero } = seatOrder(shown, (i) => i === m.you && Boolean(occupant(m, i)));
    const fmt = (chips) => money(chips, m.asset, { mode: prefs.amounts, bigBlind: m.config.big_blind, compact: true });
    const { bets, collected } = wagers(m);
    const hand = m.hand;
    const showBoard = hand && (hand.board.length || !hand.finished);
    const state = showdownState(m);
    const boardCards = [];
    for (let i = 0; i < 5; i += 1) boardCards.push(hand?.board?.[i] !== undefined ? card(hand.board[i], `board-card${markClass(boardMark(state, hand.board[i]))}`) : cardSlot());
    const paid = hand?.finished ? state?.remaining ?? 0 : hand?.pot ?? 0;
    lastShape.count = Math.max(2, order.length);
    lastShape.hero = hero;
    return {
      count: order.length,
      // A new hand number is what makes the stage deal cards instead of patching.
      round: hand ? `${m.handNumber}` : 'none',
      hero,
      info: tableInfo(m),
      board: showBoard ? boardCards : null,
      pot: paid ? h('span', { class: 'pot', title: !hand.finished && collected !== hand.pot ? t('table.inMiddle', { amount: fmt(collected) }) : null }, chipStack(paid), h('small', null, t('table.pot')), fmt(paid)) : null,
      seat: (k, spot) => seatEl(m, order[k], spot, { state, fmt, deadline: m.deadline }),
      chips: (k, spot) => {
        const seat = order[k];
        const bet = bets[seat] ?? 0;
        const now = state?.seats.get(seat);
        const pay = now?.kind === 'now' ? betChips(spot, m.result.showdown ? '' : `+${fmt(now.amount)}`, now.amount, 'bet-won') : null;
        if (pay) pay.dataset.pay = String(state.step);
        return [bet > 0 ? betChips(spot, fmt(bet), bet) : pay, m.button === seat && occupant(m, seat) ? dealerButton(spot) : null];
      },
    };
  }

  /**
   * The table before its data: the same felt, board and seat boxes the table
   * will have (from the same layout), with bones in place of players, so
   * nothing moves when it arrives.
   */
  function skeletonScene() {
    return {
      count: lastShape.count,
      hero: lastShape.hero,
      info: null,
      board: Array.from({ length: 5 }, () => cardSlot()),
      pot: null,
      seat: (k, spot) => h('div', { class: `seat seat-sk${spot.hero ? ' hero' : ''}`, 'aria-hidden': 'true', vars: { x: `${spot.x}px`, y: `${spot.y}px`, w: `${spot.w}px`, h: `${spot.h}px` } }, sk('box', 'seat-sk-plate')),
      chips: () => null,
    };
  }

  function seatEl(m, seat, spot, { state, fmt, deadline }) {
    const s = occupant(m, seat);
    const base = { x: `${spot.x}px`, y: `${spot.y}px`, w: `${spot.w}px`, h: `${spot.h}px` };
    if (!s) {
      // A free seat is drawn only for a viewer who could take it: to seated
      // players (here or at another table of this game) it is noise.
      if (kind !== 'cash' || m.you !== null || seatedElsewhere(m)) return null;
      const canSit = session.signedIn;
      return h(
        'button',
        {
          type: 'button',
          class: `seat seat-empty${chosenSeat === seat ? ' chosen' : ''}`,
          vars: base,
          'aria-label': canSit ? t('table.sitAt', { number: seat + 1 }) : t('table.seatFree', { number: seat + 1 }),
          onclick: () => {
            chosenSeat = seat;
            dockMode = null;
            paintStage();
            paintActions(true);
          },
        },
        h('span', { class: 'empty-ring' }, icon('plus')),
        h('span', { class: 'empty-label' }, t('table.sitHere')),
      );
    }
    const p = playerOf(m, seat);
    const { hero } = spot;
    const acting = m.hand && !m.hand.finished && m.hand.actor === seat;
    const folded = Boolean(p?.occupied && p.folded);
    // A finished hand clears `in_hand`; whoever was dealt in (occupied) still has their cards on show.
    const inHand = Boolean(p?.occupied && (s.in_hand || m.hand?.finished));
    const shown = state?.seats.get(seat) ?? null;
    const stack = inHand ? p.stack : s.stack;
    const name = m.names[s.player] ?? s.name ?? t('common.player');
    let tag = lastActions.get(seat) ?? null;
    if (state) tag = null;
    else if (p?.all_in && inHand && !folded) tag = 'allin';
    else if (s.leaving) tag = 'leaving';
    else if (s.missed_turns > 0 && !acting) tag = 'away';
    else if (!inHand && m.handLive) tag = tag ?? 'nexthand';
    const holeCards = inHand && !folded ? p.hole_cards ?? [null, null] : hero && inHand && p?.hole_cards ? p.hole_cards : null;
    const showdown = Boolean(m.hand?.finished && p?.hole_cards && !hero);
    // While the hand is on, the viewer's own hand is named when they ask for it (table menu). A finished hand is named by the server.
    const label = hero && prefs.handHints && p?.hole_cards && m.hand && !m.hand.finished ? handLabel(p.hole_cards, m.hand.board) : '';
    const result = shown ? plateResult(shown, fmt) : null;
    const made = shown?.hand ? handFull(shown.hand, p?.best) : '';
    const timer = acting && deadline ? h('span', { class: 'timer', dataset: { deadline: String(deadline), start: String(m.turnStartedAt ?? deadline - 30000) } }) : null;
    return playerSeat({
      spot,
      id: s.player,
      name,
      stack: fmt(stack),
      stackTitle: t('amount.chips', { count: stack }),
      label: listFormat({ style: 'narrow', type: 'unit' }).format([hero ? t('table.seat.you', { name }) : name, t('amount.chips', { count: stack }), acting ? t('table.seat.toAct') : null, tag ? t(`table.tag.${tag}`) : null, made || null].filter(Boolean)),
      acting,
      folded,
      winner: shown?.kind === 'now' ? 'now' : shown?.kind === 'won',
      result,
      marks: (p?.hole_cards ?? []).map((c) => (state && inHand && !folded ? holeMark(state, seat, c) : '')),
      sittingOut: !inHand && m.handLive,
      showdown,
      cards: holeCards,
      tag,
      handLabel: label,
      timer,
      onOpen: (event) => openPlayer(s.player, name, event.currentTarget, { agent: Boolean(s.agent), seat: t('table.stack', { amount: fmt(stack) }) }),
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

  // ----- the showdown -----
  // A finished hand steps through its phases (poker/showdown.js): the hands turn
  // over, then each pot in turn. The server keeps the hand on show for its own
  // pause, which the schedule fits; a hand seen already under way (a reload, a
  // reconnect) starts where it would be by now.

  const markClass = (mark) => (mark ? ` is-${mark}` : '');
  const showdownKey = (m) => (m.hand?.finished ? `${m.handNumber}:${m.handEndedAt ?? ''}:${m.result?.steps.length ?? 0}` : '');

  function showdownState(m) {
    if (!m.result) return null;
    const phase = showdown?.key === showdownKey(m) ? showdown.phase : lastPhase(m.result);
    return stateAt(m.result, phase);
  }

  function syncShowdown(before) {
    const key = showdownKey(model);
    if (showdown?.key === key) return;
    showdown?.stop();
    showdown = null;
    resultNote.textContent = '';
    if (!key || !model.result?.steps.length) return;
    const watched = before?.hand && !before.hand.finished && before.handNumber === model.handNumber;
    const elapsed = watched || !model.handEndedAt ? 0 : Math.min(60000, Math.max(0, api.serverNow() - model.handEndedAt));
    const run = { key, phase: 0, ready: false, stop: () => {} };
    showdown = run;
    run.stop = runSequence(schedule(model.result), elapsed, (phase) => {
      run.phase = phase;
      if (!run.ready) return;
      paintStage();
      announceShowdown(phase);
    });
    run.ready = true;
    announceShowdown(run.phase);
  }

  /** Who showed what, who won which pot: whole sentences for screen readers. */
  function announceShowdown(phase) {
    const m = model;
    resultNote.textContent = describePhase(m.result, phase, {
      who: (seat) => ({ name: nameOf(m, seat) || t('table.leftPlayer'), you: m.you === seat }),
      best: (seat) => m.hand.players[seat]?.best,
      amount: (chips) => money(chips, m.asset, { mode: prefs.amounts === 'bb' ? 'chips' : prefs.amounts }),
    });
  }

  function waitingText(m) {
    const seated = m.seats.filter(Boolean).length;
    if (kind === 'tournament') return tournament?.tournament?.phase === 'finished' ? t('table.tourneyOver') : t('table.nextHand');
    if (seated < 2) return seated === 0 ? t('table.waitingPlayers') : t('table.waitingOne');
    return t('table.nextHand');
  }

  // ----- side pane: a player, or the hand history -----
  // An inline pane over the felt (a sheet from the bottom on phones, a column
  // on the right on wide screens), never a modal: the table stays live and
  // the action dock stays usable.

  function openPane(key, build, title, opener, label = title) {
    if (panel?.key === key) return closePanel();
    panel?.destroy();
    const content = build();
    const close = iconButton({ icon: 'close', label: t('table.closePanel'), size: 'sm', onclick: closePanel });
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
    if (id.startsWith('gone:')) return;
    openPane(`player:${id}`, () => playerPanel({ id, name, ...details }), t('table.player'), opener, t('table.playerNamed', { name }));
  }

  let history = null;
  function openHistory() {
    openPane(
      'history',
      () => {
        history = handList({ table: kind === 'cash' ? route.id : undefined, tournament: kind === 'tournament' ? tournamentId : undefined, empty: t('table.noHandsHere') });
        return { el: history.el, destroy: () => ((history.destroy?.()), (history = null)) };
      },
      kind === 'cash' ? t('table.handHistory') : t('table.tournamentHands'),
    );
  }

  // ----- action dock -----
  // One fixed height in every state: a status line and one row of controls.
  // Forms float over the felt to preserve its size. Wide and landscape layouts
  // put sizing controls inline instead.

  const FINE_POINTER = window.matchMedia('(pointer: fine)');
  // Sizing sits inline only where there is room for it; phones (also held
  // sideways) and short windows size in the tray from the split button.
  const WIDE = window.matchMedia('(min-width: 1000px) and (min-height: 640px)');
  let trayWanted = null; // the tray the player opened: 'raise' | 'amount' | 'join'
  let trayEl = null;
  let trayDef = null;
  let dockKind = '';
  let raiseTo = null;

  function dockKey(m) {
    if (gone) return 'gone';
    if (!m) return 'loading';
    const seated = m.you !== null;
    if (!seated) return `out:${session.signedIn}:${seatedElsewhere(m)?.id ?? ''}:${chosenSeat}:${JSON.stringify(m.buyIn)}:${account.value ? account.balance(m.asset?.id) : '-'}:${tournamentPlace()}:${m.seats.filter((x) => !x).length}:${m.handLive}`;
    if (myTurn(m)) return `turn:${m.revision}`;
    if (dockMode === 'topup') return `topup:${m.seats[m.you]?.stack}:${account.value ? account.balance(m.asset?.id) : '-'}`;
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
    // Keep a chosen size across layout and preference changes, never across turns.
    if (kindNow !== 'turn' || actions.dataset.key?.split('|')[1] !== state) raiseTo = null;
    dockKind = kindNow;
    actions.dataset.key = key;
    actions.className = sending ? 'actions sending' : 'actions';
    const m = model;
    if (gone) return dock({ status: status('info', m ? t('table.closed') : t('table.none')), row: [action({ href: back, label: kind === 'cash' ? t('common.backToLobby') : t('table.backToTournament'), icon: 'back', variant: 'primary' })] });
    if (!m) return dock({ status: busyStatus(t('table.opening')), row: skeletonRow() });
    if (m.you === null) return paintOutside(m);
    if (myTurn(m)) return paintTurn(m);
    if (dockMode === 'topup') return paintTopUp(m);
    return paintWaiting(m);
  }

  const status = (iconName, text) => [icon(iconName), h('span', null, text)];
  // A bone the height of a status line; the words are for screen readers only.
  const busyStatus = (label) => h('span', { class: 'act-sk-status', role: 'status', 'aria-label': label }, sk('line', 'act-sk-line'));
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
      h('div', { class: 'tray-head' }, h('strong', null, def.title), iconButton({ icon: 'close', label: t('table.closePanel'), size: 'sm', onclick: () => closeTray() })),
      h('div', { class: 'tray-body' }, def.content),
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
    actions.querySelector('.act-caret')?.focus({ preventScroll: true });
    return true;
  }

  const toggleTray = (def) => (trayWanted === def.id && trayEl ? closeTray() : openTray(def));

  // Wagers can include a token symbol and fractional units. Give the amount
  // priority over the icon and keyboard hint, including after a slider change.
  function fitWager(el, detail) {
    if (!detail || !el.matches('.act-call, .act-raise')) return;
    el.classList.toggle('long-wager', detail.length > 7);
    vars(el, { digits: detail.length });
  }

  function action({ label, detail = null, icon: name, variant = 'secondary', ...attrs }, ...extra) {
    const el = button({ label, detail, icon: name, variant, size: 'lg', collapse: false, ...attrs }, ...extra);
    fitWager(el, detail);
    return el;
  }

  /**
   * The main action with its amount, and beside it (narrow screens) a caret
   * that opens the sizing tray. One tap plays the amount shown, so the common
   * size (the minimum raise, the usual buy-in) never needs the tray.
   * `label(value)` gives the main button's `{ label, detail, icon }` for an amount.
   */
  function splitAction({ main, tray, label, value, wide }) {
    const set = (v) => {
      const next = label(v);
      setButton(main, next);
      fitWager(main, next.detail);
    };
    set(value);
    if (wide) return { el: main, set };
    const caret = iconButton({ icon: 'down', label: tray.title, variant: main.classList.contains('btn-primary') ? 'primary' : 'secondary', size: 'lg', class: 'act-caret', 'aria-expanded': String(trayWanted === tray.id), onclick: () => toggleTray(tray) });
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
    return account.value?.me?.games?.tables?.find((entry) => entry.game === m.game && entry.id !== m.id) ?? null;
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
          status: [icon('trophy'), h('span', null, h('strong', null, t('table.finished', { place: entrant.place })))],
          meta: standing?.prize ? t('table.won', { amount: money(standing.prize, m.asset, { mode: 'coin' }) }) : null,
          row: [action({ href: back, label: t('table.results'), icon: 'trophy', variant: 'primary' })],
        });
      }
      return dock({ status: status('eye', m.handLive ? t('table.watching') : waitingText(m)), row: [action({ href: back, label: t('table.tournamentLobby'), icon: 'back', variant: 'ghost' })] });
    }
    const free = m.seats.filter((x) => !x).length;
    const lobby = () => action({ href: back, label: t('table.lobby'), icon: 'back', variant: 'ghost', collapse: true });
    if (!session.signedIn) {
      const join = { id: 'join', title: t('table.joinToPlay'), content: joinPanel({ intro: t('table.joinIntro'), onReady: () => (closeTray(), paintActions(true)) }) };
      return dock({
        status: status('eye', m.handLive ? t('table.watchingShort') : waitingText(m)),
        meta: free ? t('table.seatsOpen', { count: free }) : t('table.full'),
        row: [lobby(), action({ label: t('table.joinToPlay'), icon: 'user_plus', variant: 'primary', class: 'grow', onclick: () => toggleTray(join) })],
        tray: join,
      });
    }
    const elsewhere = seatedElsewhere(m);
    if (elsewhere) {
      return dock({
        status: status('seat', t('table.playElsewhere', { name: elsewhere.name })),
        meta: t('table.oneSeat'),
        row: [lobby(), action({ href: href('table', elsewhere.id), label: t('table.goToTable'), icon: 'seat', variant: 'primary', class: 'grow' })],
      });
    }
    if (!free) return dock({ status: status('users', t('table.isFull')), row: [lobby(), action({ href: back, label: t('table.findAnother'), icon: 'search', variant: 'primary', class: 'grow' })] });
    if (!account.value) return dock({ status: busyStatus(t('table.loadingBalance')), row: skeletonRow() });
    const range = m.buyIn ?? { min: m.config.min_buy_in, max: m.config.max_buy_in };
    const balance = account.balance(m.asset?.id);
    const max = Math.min(range.max, balance);
    if (max < range.min) {
      return dock({
        status: status('info', t('table.buyInStarts', { amount: money(range.min, m.asset, { mode: 'coin' }) })),
        meta: t('table.balance', { amount: money(balance, m.asset, { mode: 'coin' }) }),
        row: [lobby(), m.asset?.unit ? action({ 'aria-haspopup': 'dialog', 'aria-description': assetLabel(m.asset), onclick: () => openDeposit(m.asset.id, range.min - balance), label: t('table.deposit', { symbol: m.asset.symbol }), icon: 'deposit', variant: 'primary', class: 'grow' }) : null],
      });
    }
    const wide = WIDE.matches;
    const bb = m.config.big_blind;
    const start = Math.min(max, Math.max(range.min, bb * 100));
    const def = { id: 'amount', title: range.min > m.config.min_buy_in ? t('table.buyInAtLeast') : t('table.buyIn'), content: null };
    let split = null;
    const control = amountControl({
      min: range.min,
      max,
      value: start,
      asset: m.asset,
      label: t('table.buyIn'),
      presets: [
        { label: t('table.min'), value: range.min },
        { label: '100 BB', value: start },
        { label: t('table.maxPreset'), value: max },
      ],
      onChange: (v) => split?.set(v),
    });
    def.content = control.el;
    const sit = action({ label: t('table.sitDown'), icon: 'seat', variant: 'primary', class: 'act-main' });
    split = splitAction({ main: sit, tray: def, wide, value: control.value, label: (v) => ({ label: chosenSeat === null ? t('table.sitDown') : t('table.sitAt', { number: chosenSeat + 1 }), detail: t('table.buyInDetail', { amount: money(v, m.asset, { mode: 'coin' }) }) }) });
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
      status: status('seat', chosenSeat !== null ? t('table.buyInToSit', { number: chosenSeat + 1 }) : m.handLive ? t('table.pickSeat') : waitingText(m)),
      meta: t('table.balance', { amount: money(balance, m.asset, { mode: 'coin' }) }),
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
    const cancel = action({ label: t('common.cancel'), icon: 'close', variant: 'ghost', collapse: true, onclick: () => ((dockMode = null), paintActions(true)) });
    const meta = t('table.stackBalance', { stack: fmtInt(s.stack), balance: money(balance, m.asset, { mode: 'coin' }) });
    if (maxAdd < minAdd) {
      const full = s.stack >= m.config.max_buy_in;
      const deposit = !full && m.asset?.unit ? action({
        label: t('table.deposit', { symbol: m.asset.symbol }), icon: 'deposit', variant: 'primary', class: 'grow',
        'aria-haspopup': 'dialog', 'aria-description': assetLabel(m.asset), onclick: () => openDeposit(m.asset.id, minAdd - balance),
      }) : null;
      return dock({ status: status('info', full ? t('table.stackMax') : t('table.noBalance')), meta, row: [cancel, deposit] });
    }
    const wide = WIDE.matches;
    const def = { id: 'amount', title: t('table.topUp'), content: null };
    let split = null;
    const control = amountControl({ min: minAdd, max: maxAdd, value: maxAdd, asset: m.asset, label: t('table.topUp'), presets: [{ label: t('table.min'), value: minAdd }, { label: t('table.toMax'), value: maxAdd }], onChange: (v) => split?.set(v) });
    def.content = control.el;
    const add = action({ label: t('table.addChips'), icon: 'chip', variant: 'primary', class: 'act-main' });
    split = splitAction({ main: add, tray: def, wide, value: control.value, label: (v) => ({ label: t('table.addChips'), detail: fmtInt(v) }) });
    add.addEventListener('click', () =>
      busy(add, async () => {
        const view = await api.post(`/v1/tables/${m.id}/rebuy`, { chips: control.value });
        dockMode = null;
        closeTray();
        feed.offer(view);
        refreshAccount();
        paintActions(true);
        toast(t('table.chipsAdded'), { kind: 'success' });
      }),
    );
    return dock({ status: status('topup', t('table.topUpStack')), meta, side: wide ? control.el : null, row: [cancel, split.el], tray: wide ? null : def });
  }

  function paintTurn(m) {
    const legal = m.hand.legal;
    const p = playerOf(m, m.you);
    const fmt = (c) => money(c, m.asset, { mode: prefs.amounts, bigBlind: m.config.big_blind });
    const canRaise = legal.min_raise_to != null && legal.max_raise_to > legal.min_raise_to;
    const opening = m.hand.current_bet === 0;
    const wide = WIDE.matches;
    const kbd = (key) => (wide ? h('kbd', null, key) : null);
    const fold = action({ label: t('table.tag.fold'), icon: 'fold', class: 'act-fold', 'aria-keyshortcuts': 'F', onclick: () => send({ type: 'fold' }) }, kbd('F'));
    const passive = legal.can_check
      ? action({ label: t('table.tag.check'), icon: 'check', class: 'act-call', 'aria-keyshortcuts': 'C', onclick: () => send({ type: 'check' }) }, kbd('C'))
      : legal.can_call
        ? action({ label: t('table.tag.call'), detail: fmt(Math.min(legal.to_call, p.stack)), icon: 'chip', class: 'act-call', 'aria-keyshortcuts': 'C', onclick: () => send({ type: 'call' }) }, kbd('C'))
        : null;
    let raise = null;
    let side = null;
    let tray = null;
    let shortcuts = null;
    if (canRaise) {
      const presets = raisePresets(m.hand).map(({ key, value }) => ({ label: t(key), value }));
      const main = action({ label: opening ? t('table.tag.bet') : t('table.tag.raise'), icon: 'raise', variant: 'primary', class: 'act-raise', 'aria-keyshortcuts': 'R' }, kbd('R'));
      let split = null;
      const sizing = amountControl({
        min: legal.min_raise_to, max: legal.max_raise_to, value: raiseTo ?? legal.min_raise_to,
        asset: m.asset, label: opening ? t('table.betSize') : t('table.raiseTo'), presets,
        onChange: (v) => {
          raiseTo = v;
          split.set(v);
          shortcuts?.querySelectorAll('button').forEach((button) =>
            button.setAttribute('aria-pressed', String(Number(button.dataset.value) === v)));
        },
      });
      tray = { id: 'raise', title: opening ? t('table.betSize') : t('table.raiseTo'), content: sizing.el };
      // The button always plays the amount it shows: the minimum until the player sizes it.
      const label = (v) => (v >= legal.max_raise_to ? { label: t('table.tag.allin'), detail: fmt(v), icon: 'bolt' } : { label: opening ? t('table.tag.bet') : t('table.raiseTo'), detail: fmt(v), icon: 'raise' });
      split = splitAction({ main, tray, wide, value: sizing.value, label });
      if (wide) side = sizing.el;
      // On phones, preview a pot fraction without covering play or placing
      // a bet. The raise button is still the only control that commits it.
      else {
        shortcuts = h('div', { class: 'quick-size', role: 'group', 'aria-label': tray.title },
          presets.map(({ label, value }) => button({
            label, size: 'sm', dataset: { value }, 'aria-pressed': String(sizing.value === value),
            'aria-label': `${label}: ${fmt(value)}`, onclick: () => sizing.set(value),
          })));
      }
      main.addEventListener('click', () => {
        const to = sizing.value;
        send(to >= legal.max_raise_to && legal.all_in_to === legal.max_raise_to ? { type: 'all_in' } : { type: 'raise', to });
      });
      raise = split.el;
    } else if (shoveOnly(m.hand)) {
      raise = action({ label: t('table.tag.allin'), detail: fmt(legal.all_in_to), icon: 'bolt', variant: 'primary', class: 'act-raise', 'aria-keyshortcuts': 'R', onclick: () => send({ type: 'all_in' }) }, kbd('R'));
    }
    dock({
      // The pot is on the felt, the street on the board and the call on its button.
      status: [icon('clock'), h('span', null, h('strong', null, t('table.yourTurn')))],
      meta: m.deadline ? h('bdi', { class: 'turn-time', role: 'timer', dir: 'ltr' }) : null,
      side,
      row: [fold, passive, raise],
      tray: wide ? null : tray,
    });
    actions.classList.add('turn');
    if (shortcuts) actions.querySelector('.act-body').prepend(shortcuts);
    if (m.deadline) actions.querySelector('.act-status').after(h('div', { class: 'turn-clock', 'aria-hidden': 'true' }, h('span', { class: 'turn-bar' })));
    // Focus Check or Call, not Fold, when the player uses a keyboard.
    if (FINE_POINTER.matches && document.activeElement === document.body) actions.querySelector('.act-call')?.focus({ preventScroll: true });
  }

  function paintWaiting(m) {
    const s = m.seats[m.you];
    const p = playerOf(m, m.you);
    const live = m.hand && !m.hand.finished && s?.in_hand && p && !p.folded && !p.all_in;
    const fmt = (c) => money(c, m.asset, { mode: prefs.amounts, bigBlind: m.config.big_blind });
    const topUp = (primary) => action({ label: t('table.topUp'), icon: 'chip', variant: primary ? 'primary' : 'ghost', collapse: !primary, class: primary ? 'grow' : '', onclick: () => ((dockMode = 'topup'), paintActions(true)) });
    if (s?.leaving) {
      return dock({ status: status('leave', t('table.leavesAfter')), row: [action({ href: back, label: t('table.lobby'), icon: 'back', variant: 'ghost' })] });
    }
    if (kind === 'cash' && s && s.stack === 0 && !(p && s.in_hand && !p.folded)) {
      return dock({ status: status('topup', t('table.outOfChips')), row: [leaveButton(), topUp(true)] });
    }
    if (!live) {
      const note = !m.handLive ? waitingText(m) : m.hand?.finished ? t('table.nextHand') : p?.folded ? t('table.foldedWaiting') : p?.all_in ? t('table.allInLuck') : t('table.dealtNext');
      return dock({
        status: status(p?.all_in && m.handLive ? 'bolt' : 'clock', note),
        // Leave and Top up share the row evenly, both with their words.
        row: kind === 'cash' ? [leaveButton(), action({ label: t('table.topUp'), icon: 'chip', variant: 'ghost', onclick: () => ((dockMode = 'topup'), paintActions(true)) })] : [action({ href: back, label: t('table.tournamentLobby'), icon: 'trophy', variant: 'ghost' })],
      });
    }
    // Pre-actions: decided now, played the moment the turn comes.
    const toCall = Math.min(p.stack, Math.max(0, m.hand.current_bet - p.street_bet));
    const options = toCall === 0
      ? [
          { key: 'check_fold', label: t('table.checkFold'), icon: 'fold' },
          { key: 'check', label: t('table.tag.check'), icon: 'check' },
          { key: 'call_any', label: t('table.callAny'), icon: 'chip' },
        ]
      : [
          { key: 'fold', label: t('table.tag.fold'), icon: 'fold' },
          { key: `call:${toCall}`, label: t('table.callAmount', { amount: fmt(toCall) }), icon: 'chip' },
          { key: 'call_any', label: t('table.callAny'), icon: 'chip' },
        ];
    // Once facing a bet, Check/Fold must remain visible and cancellable as Fold.
    const chosen = toCall && preAction?.kind === 'check_fold' ? 'fold' : preAction?.call ? `call:${preAction.call}` : preAction?.kind;
    dock({
      status: [icon('clock'), h('span', null, nameOf(m, m.hand.actor) ? t('table.toAct', { name: nameOf(m, m.hand.actor) }) : t('table.nextToAct'))],
      row: options.map((o) =>
        action({
          label: o.label,
          icon: chosen === o.key ? 'check' : o.icon,
          class: 'pre-btn',
          'aria-pressed': String(chosen === o.key),
          onclick: () => {
            preAction = chosen === o.key ? null : o.key.startsWith('call:') ? { call: toCall } : { kind: o.key };
            paintActions(true);
          },
        }),
      ),
    });
    const row = actions.querySelector('.act-row');
    row.setAttribute('role', 'group');
    row.setAttribute('aria-label', t('table.actInAdvance'));
  }

  function leaveButton() {
    return confirmButton({ label: t('table.leave'), confirmLabel: t('table.tapToLeave'), icon: 'leave', variant: 'ghost', size: 'lg', class: 'act-leave', onConfirm: () => leave() });
  }


  async function leave() {
    try {
      const view = await api.post(`/v1/tables/${model.id}/leave`);
      preAction = null;
      feed.offer(view);
      refreshAccount();
      toast(view.table.you === null ? t('table.left') : t('table.leavesAfterShort'), { kind: 'success' });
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
    const type = preActionType(preAction, m.hand.legal);
    preAction = null;
    if (!type || sending) return false;
    send({ type });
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
      vars(bar2, { left: Math.min(1, left / total).toFixed(4) });
      bar2.classList.toggle('low', left < 8000);
      const timer = actions.querySelector('.turn-time');
      const seconds = Math.ceil(left / 1000);
      const time = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
      if (timer.textContent !== time) timer.textContent = time;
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
        render(stageView.center, emptyState({ iconName: 'search', title: kind === 'cash' ? t('table.notFound') : t('table.tourneyNotFound'), text: t('table.notFoundText') }));
        setMeta({ title: t('table.notFound'), noindex: true });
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
    noteRoster(model);
    syncShowdown(prev);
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
    if (prev && (prev.you !== model.you || prev.handNumber !== model.handNumber || prev.hand?.street !== model.hand?.street)) preAction = null;
    if (myTurn(model)) {
      dockMode = null;
      const turnKey = `${model.handNumber}:${model.hand.street}:${model.revision}`;
      if (!runPreAction(model) && alertedFor !== turnKey && !alertedFor.startsWith(`hurry:${model.revision}`)) {
        alertedFor = turnKey;
        if (!prev || !myTurn(prev)) {
          yourTurn();
          announcer.textContent = t('table.yourTurnSentence');
        }
      }
    }
    if (!prev || prev.name !== model.name) setMeta({ title: model.name, description: t('table.description', { name: model.name, blinds: `${money(model.config.small_blind, model.asset)}/${money(model.config.big_blind, model.asset)}` }), path: route.canonical });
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
        const info = overview.tournament;
        const me = info.entrants.find((e) => e.player === session.id);
        // Follow the player when the tournament moves them to another table.
        if (me && me.place === null && info.your_table !== null && info.your_table !== undefined && info.your_table !== tableNo) {
          toast(t('table.moved', { number: info.your_table + 1 }));
          if (voice?.active) voiceCarry = { tournament: tournamentId, mic: voice.mic, cam: voice.cam };
          go(href('tournament', tournamentId, 'table', info.your_table), { replace: true });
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
    const tables = (account.value?.me?.games?.tables ?? []).filter((entry) => entry.id !== route.id);
    const ids = new Set(tables.map((entry) => entry.id));
    for (const [id, entry] of others) {
      if (!ids.has(id)) {
        entry.release();
        others.delete(id);
      }
    }
    for (const info of tables) {
      if (others.has(info.id)) continue;
      const entry = { info, turn: false, release: null };
      entry.release = tableFeed(info.id).use((view) => {
        const turn = Boolean(view && view.table.you !== null && view.table.hand && !view.table.hand.finished && view.table.hand.actor === view.table.you);
        if (turn !== entry.turn) {
          entry.turn = turn;
          paintOthers();
        }
      });
      others.set(info.id, entry);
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
    if (event.key === 'Escape') return closeSpotlight() || closeTray() || closePanel() || closeMenu();
    if (event.repeat || event.isComposing || menuOpen || panel || spotlight || event.target.closest?.('input, textarea, select, [contenteditable]')) return;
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

  paintBar();
  paintActions();
  rafId = requestAnimationFrame(tick);

  return {
    destroy() {
      for (const release of releases) release();
      showdown?.stop();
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
