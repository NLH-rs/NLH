// The hand replay: a felt that plays a finished hand back one event at a time
// (the deal, each blind and action, each street, the result) with play/pause,
// stepping, a scrubber, speeds and the keyboard, and a log beside it.
//
// The felt is the table's own (ui/stage.js, ui/seat.js), so a replay looks
// like the table did. Hole cards appear only as the server returned them:
// your own, those tabled at showdown, and everyone's once the hand is public.

import * as api from '../core/api.js';
import { h, render, vars } from '../core/dom.js';
import { fmtInt, fmtRelative, fmtWhen, money } from '../core/format.js';
import { setMeta } from '../core/meta.js';
import { notesChanged } from '../core/players.js';
import { prefs, prefsChanged } from '../core/prefs.js';
import { absolute, hasNavigated, href } from '../core/router.js';
import { session, sessionChanged } from '../core/session.js';
import { assetById } from '../core/store.js';
import { card, cardSlot, cardText } from '../poker/cards.js';
import { bestHand, describe, handLabel } from '../poker/handrank.js';
import { buildReplay, holeCards } from '../poker/replay.js';
import { emptyState, errorText, fail, sk, toast } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { playerPanel } from '../ui/playerpanel.js';
import { playerSeat } from '../ui/seat.js';
import { betChips, chipStack, createStage, dealerButton } from '../ui/stage.js';

const SPEEDS = [1, 2, 4];
const STREET_NAMES = { preflop: 'Pre-flop', flop: 'Flop', turn: 'Turn', river: 'River', showdown: 'Showdown' };
const TAGS = { small_blind: 'SB', big_blind: 'BB', ante: 'Ante', fold: 'Fold', check: 'Check', call: 'Call', bet: 'Bet', raise: 'Raise', all_in: 'All-in' };
const MADE_HANDS = {
  high_card: 'High card',
  pair: 'Pair',
  two_pair: 'Two pair',
  three_of_a_kind: 'Three of a kind',
  straight: 'Straight',
  flush: 'Flush',
  full_house: 'Full house',
  four_of_a_kind: 'Four of a kind',
  straight_flush: 'Straight flush',
};
/** How long a step stays on screen at 1x, in ms. */
const DWELL = { deal: 1500, action: 1300, street: 1400 };

export function mountHand(root, route) {
  const wide = window.matchMedia('(min-width: 1000px) and (min-height: 560px)');
  let hand = null;
  let replay = null;
  let index = 0;
  let shownIndex = -1;
  let shownBoard = 0;
  let playing = false;
  let speed = 1;
  let timer = 0;
  let logOpen = false;
  let side = 'log'; // 'log' | the player id shown in the pane
  let playerView = null;

  const backLink = h('a', { class: 'icon-btn rbar-back', 'aria-label': 'Back' }, icon('back'));
  const title = h('div', { class: 'tbar-title rbar-title' }, sk('line'));
  const shareButton = h('button', { type: 'button', class: 'icon-btn', 'aria-label': 'Share this hand', onclick: share }, icon('share'));
  const bar = h('header', { class: 'tbar rbar' }, backLink, title, shareButton);
  const stageView = createStage({ scene: () => buildScene(), label: 'Hand replay' });
  const caption = h('p', { class: 'rcaption', role: 'status', 'aria-live': 'polite' });
  const reveal = h('p', { class: 'rreveal', hidden: true });
  const main = h('div', { class: 'rstage-col' }, stageView.el, caption, reveal);
  const side_ = h('aside', { class: 'rside', 'aria-label': 'Hand log' });
  const body = h('div', { class: 'rmain' }, main, side_);
  const scrub = h('input', { type: 'range', class: 'rscrub ac-range', min: '0', max: '0', step: '1', value: '0', 'aria-label': 'Step through the hand', oninput: () => seek(Number(scrub.value)) });
  const count = h('span', { class: 'rcount' });
  const play = h('button', { type: 'button', class: 'rplay', 'aria-label': 'Play', onclick: toggle });
  const speedButton = h('button', { type: 'button', class: 'rspeed', 'aria-label': 'Playback speed 1x', onclick: cycleSpeed }, '1×');
  const logToggle = h('button', { type: 'button', class: 'rbtn rlog-toggle', 'aria-label': 'Show the log', 'aria-expanded': 'false', onclick: () => ((logOpen = !logOpen), paintPane()) }, icon('list'));
  const controls = h(
    'footer',
    { class: 'rcontrols', 'aria-label': 'Replay controls' },
    h('div', { class: 'rscrub-row' }, scrub, count),
    h(
      'div',
      { class: 'rbuttons' },
      logToggle,
      h('button', { type: 'button', class: 'rbtn rfirst', 'aria-label': 'First step', onclick: () => seek(0) }, icon('first')),
      h('button', { type: 'button', class: 'rbtn', 'aria-label': 'Previous step', 'aria-keyshortcuts': 'ArrowLeft', onclick: () => seek(index - 1) }, icon('back')),
      play,
      h('button', { type: 'button', class: 'rbtn', 'aria-label': 'Next step', 'aria-keyshortcuts': 'ArrowRight', onclick: () => seek(index + 1) }, icon('chevron')),
      h('button', { type: 'button', class: 'rbtn rlast', 'aria-label': 'Last step', onclick: () => seek(Infinity) }, icon('last')),
      speedButton,
    ),
  );
  const screen = h('div', { class: 'replay-screen' }, bar, body, controls);
  render(root, screen);
  render(stageView.center, h('div', { class: 'stage-skeleton', role: 'status', 'aria-label': 'Opening the hand' }, sk('circle', 'sk-felt'), h('div', { class: 'sk-board' }, Array.from({ length: 5 }, () => sk('box')))));
  screen.classList.add('loading');

  // ----- words -----

  const asset = () => assetById(hand?.asset);
  const fmt = (chips) => money(chips, asset(), { mode: prefs.amounts, bigBlind: hand?.big_blind ?? 0 });
  const fmtShort = (chips) => money(chips, asset(), { mode: prefs.amounts, bigBlind: hand?.big_blind ?? 0, compact: true });
  const nameOf = (seat) => replay.seats.find((s) => s.seat === seat)?.name ?? 'Player';
  const me = () => session.id;

  /** The made hand of a winner: the exact hand when the cards are on view, else the server's name. */
  function madeHand(frame, seat) {
    const entry = replay.seats.find((s) => s.seat === seat);
    const cards = entry && holeCards(hand, entry, frame, me());
    if (cards && cards[0] !== null && frame.board.length >= 5) return describe(bestHand([...cards, ...frame.board]));
    const named = frame.result.handNames[seat];
    return named ? MADE_HANDS[named] ?? named : '';
  }

  function resultLines(frame) {
    const { payouts, returns } = frame.result;
    const lines = Object.entries(payouts).map(([seat, amount]) => {
      const made = madeHand(frame, Number(seat));
      return { seat: Number(seat), text: `${nameOf(Number(seat))} wins ${fmt(amount)}`, made };
    });
    const given = Object.entries(returns).map(([seat, amount]) => ({ seat: Number(seat), text: `${fmt(amount)} returned to ${nameOf(Number(seat))}`, made: '' }));
    return [...lines, ...given];
  }

  function describeFrame(frame) {
    if (frame.kind === 'deal') return `Cards are dealt · blinds ${fmt(hand.small_blind)}/${fmt(hand.big_blind)}`;
    if (frame.kind === 'street') return `${STREET_NAMES[frame.street]}: ${frame.board.slice(-(frame.street === 'flop' ? 3 : 1)).map(cardText).join(' ')}`;
    if (frame.kind === 'result') return `Hand complete · pot ${fmt(hand.pot)}`;
    const a = frame.action;
    const who = nameOf(a.seat);
    switch (a.type) {
      case 'small_blind':
        return `${who} posts the small blind ${fmt(a.amount)}`;
      case 'big_blind':
        return `${who} posts the big blind ${fmt(a.amount)}`;
      case 'ante':
        return `${who} posts the ante ${fmt(a.amount)}`;
      case 'fold':
        return `${who} folds`;
      case 'check':
        return `${who} checks`;
      case 'call':
        return `${who} calls ${fmt(a.amount)}`;
      case 'bet':
        return `${who} bets ${fmt(a.to)}`;
      case 'raise':
        return `${who} raises to ${fmt(a.to)}`;
      default:
        return `${who} is all in for ${fmt(a.to)}`;
    }
  }

  // ----- the felt -----

  function buildScene() {
    if (!replay) return null;
    const frame = replay.frames[index];
    const dealt = replay.seats;
    const mine = dealt.findIndex((s) => s.player === me());
    const start = Math.max(0, mine);
    const order = [...dealt.slice(start), ...dealt.slice(0, start)];
    const result = frame.kind === 'result' ? frame.result : null;
    // Only cards dealt after the last painted frame animate in.
    const board = Array.from({ length: 5 }, (_, i) => (frame.board[i] === undefined ? cardSlot() : card(frame.board[i], i >= shownBoard ? 'board-card' : 'board-card still')));
    return {
      count: order.length,
      hero: mine >= 0,
      live: frame.kind !== 'result',
      board,
      pot: frame.pot ? h('span', { class: 'pot' }, chipStack(frame.pot), h('small', null, 'Pot'), fmtShort(frame.pot)) : null,
      result: result ? resultLines(frame).map((l) => (l.made ? `${l.text} · ${l.made}` : l.text)).join(' · ') : '',
      seat: (k, spot) => {
        const entry = order[k];
        const st = frame.seats[entry.seat];
        const hero = entry.player === me();
        const cards = holeCards(hand, entry, frame, me());
        const faceUp = Boolean(cards && cards[0] !== null);
        const won = (result?.payouts[entry.seat] ?? 0) > 0;
        let tag = TAGS[st.last] ?? null;
        if (st.allIn && !st.folded && st.last !== null) tag = 'All-in';
        // The result frame shows who won by the glow, the chips and the banner; actions are history by then.
        if (result) tag = st.folded ? 'Fold' : null;
        return playerSeat({
          spot,
          id: entry.player,
          name: entry.name,
          stack: fmtShort(st.stack),
          label: `${entry.name}${hero ? ' (you)' : ''}, ${fmtInt(st.stack)} chips${tag ? `, ${tag}` : ''}`,
          hero,
          acting: frame.actor === entry.seat && frame.kind === 'action',
          folded: st.folded,
          winner: won,
          showdown: faceUp && !hero,
          cards,
          tag,
          handLabel: faceUp && (hero || frame.kind === 'result') ? handLabel(cards, frame.board) : '',
          onOpen: () => openPlayer(entry.player, entry.name),
        });
      },
      chips: (k, spot) => {
        const entry = order[k];
        const st = frame.seats[entry.seat];
        const won = result?.payouts[entry.seat] ?? 0;
        return [
          st.bet > 0 ? betChips(spot, fmtShort(st.bet), st.bet) : won > 0 ? betChips(spot, `+${fmtShort(won)}`, won, 'bet-won') : null,
          hand.button === entry.seat ? dealerButton(spot) : null,
        ];
      },
    };
  }

  // ----- the log -----

  const logList = h('ol', { class: 'rlog' });

  function paintLog() {
    const items = [];
    let street = null;
    for (const frame of replay.frames) {
      if (frame.kind !== 'result' && frame.street !== street) {
        street = frame.street;
        items.push(h('li', { class: 'rlog-street', 'aria-hidden': 'true' }, STREET_NAMES[street]));
      }
      let content;
      if (frame.kind === 'result') {
        items.push(h('li', { class: 'rlog-street', 'aria-hidden': 'true' }, 'Result'));
        content = resultLines(frame).map((l) => h('span', { class: 'rlog-win' }, l.text, l.made ? h('em', null, l.made) : null));
      } else content = describeFrame(frame);
      items.push(
        h(
          'li',
          { class: `rlog-item kind-${frame.kind}`, dataset: { step: String(frame.index) } },
          h('button', { type: 'button', onclick: () => seek(frame.index) }, h('span', { class: 'rlog-n' }, String(frame.index + 1)), h('span', { class: 'rlog-text' }, content)),
        ),
      );
    }
    render(logList, items);
    markLog();
  }

  function markLog() {
    for (const li of logList.querySelectorAll('.rlog-item')) {
      const current = Number(li.dataset.step) === index;
      li.classList.toggle('current', current);
      li.classList.toggle('done', Number(li.dataset.step) < index);
      li.firstChild.toggleAttribute('aria-current', current);
      if (current) {
        const box = side_.querySelector('.rlog-box');
        if (box && side === 'log') box.scrollTop = Math.max(0, li.offsetTop - box.clientHeight / 2 + li.offsetHeight / 2);
      }
    }
  }

  function paintPane() {
    const open = wide.matches || logOpen;
    side_.classList.toggle('open', open);
    logToggle.setAttribute('aria-expanded', String(logOpen));
    logToggle.setAttribute('aria-label', logOpen ? 'Hide the log' : 'Show the log');
    logToggle.classList.toggle('active', logOpen);
    if (!replay) return;
    if (side === 'log') {
      render(side_, h('div', { class: 'pane-bar' }, h('strong', null, 'Hand log'), h('span', { class: 'muted small' }, `${replay.frames.length} steps`), h('button', { type: 'button', class: 'icon-btn log-close', 'aria-label': 'Close the log', onclick: () => ((logOpen = false), paintPane()) }, icon('close'))), h('div', { class: 'rlog-box' }, logList));
      markLog();
    }
  }

  function openPlayer(id, name) {
    if (side === id) return closePlayer();
    playerView?.destroy();
    playerView = playerPanel({ id, name });
    side = id;
    logOpen = true;
    render(
      side_,
      h('div', { class: 'pane-bar' }, h('button', { type: 'button', class: 'btn btn-ghost btn-sm', onclick: closePlayer }, icon('back'), 'Log'), h('strong', null, name), h('button', { type: 'button', class: 'icon-btn pane-close', 'aria-label': 'Close', onclick: closePlayer }, icon('close'))),
      h('div', { class: 'pane-body' }, playerView.el),
    );
    paintPane();
    side_.classList.add('open');
  }

  function closePlayer() {
    playerView?.destroy();
    playerView = null;
    side = 'log';
    paintPane();
  }

  // ----- stepping -----

  function paintStep() {
    const frame = replay.frames[index];
    stageView.paint();
    shownBoard = frame.board.length;
    shownIndex = index;
    caption.textContent = describeFrame(frame);
    count.textContent = `${index + 1} / ${replay.frames.length}`;
    scrub.value = String(index);
    scrub.setAttribute('aria-valuetext', `Step ${index + 1} of ${replay.frames.length}: ${caption.textContent}`);
    vars(scrub, { fill: `${replay.frames.length > 1 ? (index / (replay.frames.length - 1)) * 100 : 100}%` });
    markLog();
    paintPlay();
  }

  function paintPlay() {
    const atEnd = index >= replay.frames.length - 1;
    play.replaceChildren(icon(playing ? 'pause' : 'play'));
    play.setAttribute('aria-label', playing ? 'Pause' : atEnd ? 'Play again' : 'Play');
    play.setAttribute('aria-keyshortcuts', 'Space');
    screen.classList.toggle('playing', playing);
  }

  function seek(to) {
    if (!replay) return;
    const next = Math.max(0, Math.min(replay.frames.length - 1, to));
    if (next === shownIndex) return;
    // Jumping around is not a playback of the cards that were dealt before.
    if (next !== shownIndex + 1) shownBoard = Math.min(shownBoard, replay.frames[next].board.length);
    index = next;
    if (index >= replay.frames.length - 1) stop();
    paintStep();
    if (playing) schedule();
  }

  function schedule() {
    clearTimeout(timer);
    const frame = replay.frames[index];
    timer = setTimeout(() => seek(index + 1), (DWELL[frame.kind] ?? 1300) / speed);
  }

  function stop() {
    playing = false;
    clearTimeout(timer);
    paintPlay();
  }

  function toggle() {
    if (!replay) return;
    if (playing) return stop();
    if (index >= replay.frames.length - 1) {
      shownBoard = 0;
      index = 0;
      paintStep();
    }
    playing = true;
    paintPlay();
    schedule();
  }

  function cycleSpeed() {
    speed = SPEEDS[(SPEEDS.indexOf(speed) + 1) % SPEEDS.length];
    speedButton.textContent = `${speed}×`;
    speedButton.setAttribute('aria-label', `Playback speed ${speed}x`);
    if (playing) schedule();
  }

  function onKey(event) {
    if (event.metaKey || event.ctrlKey || event.altKey || !replay) return;
    const target = event.target;
    const typing = target.closest?.('input:not([type="range"]), textarea, [contenteditable]');
    if (typing) return;
    if (event.key === 'Escape' && (side !== 'log' || logOpen)) {
      if (side !== 'log') closePlayer();
      else {
        logOpen = false;
        paintPane();
      }
      return;
    }
    const onControl = target.closest?.('button, a');
    const onRange = target === scrub;
    if (event.key === ' ' && !onControl) {
      event.preventDefault();
      toggle();
    } else if (event.key === 'ArrowRight' && !onRange) {
      event.preventDefault();
      seek(index + 1);
    } else if (event.key === 'ArrowLeft' && !onRange) {
      event.preventDefault();
      seek(index - 1);
    } else if (event.key === 'Home' && !onRange) {
      event.preventDefault();
      seek(0);
    } else if (event.key === 'End' && !onRange) {
      event.preventDefault();
      seek(Infinity);
    }
  }

  // ----- data -----

  function paintReveal() {
    const note = hand.reveal === 'all' ? 'Every player’s cards are revealed.' : revealNote();
    reveal.hidden = !note;
    reveal.textContent = note;
  }

  function revealNote() {
    if (hand.reveal_at === null || hand.reveal_at === undefined) return 'Cards that were not shown at showdown stay hidden.';
    if (hand.reveal_at <= api.serverNow()) return 'Folded cards are public now. Reload to see them.';
    return `Folded cards are revealed ${fmtRelative(hand.reveal_at, api.serverNow())}.`;
  }

  function paintHeader() {
    const stakes = `${fmt(hand.small_blind)}/${fmt(hand.big_blind)}`;
    const where = hand.tournament ? `Tournament · table ${hand.table_number + 1}` : `NLH ${stakes}`;
    render(title, h('strong', null, `Hand #${fmtInt(hand.hand_number)}`), h('span', null, `${where} · ${fmtWhen(hand.ended_at)}`));
    const to = hand.tournament ? href('tournament', hand.tournament) : href('table', hand.table);
    backLink.setAttribute('href', to);
    backLink.setAttribute('aria-label', hasNavigated() ? 'Back' : hand.tournament ? 'Back to the tournament' : 'Back to the table');
  }

  backLink.addEventListener('click', (event) => {
    if (!hasNavigated() || event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    history.back();
  });

  async function share() {
    const url = absolute(href('hand', route.id));
    const text = `Hand #${hand?.hand_number ?? ''}`.trim();
    try {
      if (navigator.share && window.matchMedia('(pointer: coarse)').matches) await navigator.share({ title: text, url });
      else {
        await navigator.clipboard.writeText(url);
        toast('Link copied.', { kind: 'success' });
      }
    } catch (error) {
      if (error?.name !== 'AbortError') toast('Copy is blocked by the browser. Copy the address instead.', { kind: 'error' });
    }
  }

  function winnersSummary() {
    const winners = (hand.winners ?? []).map((w) => `${w.name} won ${fmt(w.amount)}`).join(', ');
    return winners ? `${winners}.` : '';
  }

  async function load() {
    try {
      const next = await api.fetchHand(route.id);
      const first = hand === null;
      hand = next;
      replay = buildReplay(hand);
      const wanted = Number(route.params.get('step'));
      index = first ? (Number.isInteger(wanted) && wanted > 0 ? Math.min(wanted, replay.frames.length - 1) : 0) : Math.min(index, replay.frames.length - 1);
      screen.classList.remove('loading', 'failed');
      scrub.max = String(replay.frames.length - 1);
      paintHeader();
      paintReveal();
      paintLog();
      paintPane();
      shownBoard = replay.frames[index].board.length;
      paintStep();
      setMeta({
        title: `Hand #${hand.hand_number} replay`,
        description: `Replay of hand #${hand.hand_number} at ${hand.tournament ? 'a tournament table' : 'a cash table'}, blinds ${hand.small_blind}/${hand.big_blind}. ${winnersSummary()}`.trim(),
        path: route.canonical,
      });
    } catch (error) {
      if (hand) return fail(error);
      screen.classList.remove('loading');
      screen.classList.add('failed');
      const notFound = error.status === 404;
      render(
        body,
        emptyState({
          iconName: 'cards',
          title: notFound ? 'Hand not found' : 'Could not open this hand',
          text: notFound ? 'This hand does not exist.' : errorText(error),
          action: notFound ? h('a', { class: 'btn btn-primary', href: '/' }, 'Back to the lobby') : h('button', { type: 'button', class: 'btn btn-primary', onclick: () => ((screen.classList.remove('failed'), render(body, main, side_), screen.classList.add('loading')), load()) }, 'Try again'),
        }),
      );
      setMeta({ title: notFound ? 'Hand not found' : 'Hand', noindex: true });
    }
  }

  const releases = [
    // Your own cards come with your token: fetch again after signing in or out.
    sessionChanged.on(() => hand && load()),
    prefsChanged.on(() => replay && (paintLog(), paintStep())),
    notesChanged.on(() => replay && stageView.paint()),
  ];
  const onWide = () => paintPane();
  wide.addEventListener('change', onWide);
  document.addEventListener('keydown', onKey);
  load();

  return {
    destroy() {
      clearTimeout(timer);
      stageView.destroy();
      playerView?.destroy();
      for (const release of releases) release();
      wide.removeEventListener('change', onWide);
      document.removeEventListener('keydown', onKey);
    },
  };
}
