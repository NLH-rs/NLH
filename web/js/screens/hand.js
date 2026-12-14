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
import { boardMark, buildResult, describePhase, handFull, holeMark, plateResult, runSequence, schedule as pace, stateAt } from '../poker/showdown.js';
import { listFormat, t } from '../core/i18n.js';
import { buildReplay, holeCards } from '../poker/replay.js';
import { emptyState, errorText, fail, sk, stageSkeleton, toast } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { playerPanel } from '../ui/playerpanel.js';
import { playerSeat } from '../ui/seat.js';
import { betChips, chipStack, createStage, dealerButton } from '../ui/stage.js';

const SPEEDS = [1, 2, 4];
// What a recorded action leaves on the seat: a tag kind (its text is `table.tag.<kind>`).
const TAGS = { small_blind: 'sb', big_blind: 'bb', ante: 'ante', fold: 'fold', check: 'check', call: 'call', bet: 'bet', raise: 'raise', all_in: 'allin' };
const streetName = (street) => t(`replay.street.${street}`);
/** How long a step stays on screen at 1x, in ms. */
const DWELL = { deal: 1500, action: 1300, street: 1400 };

/** The hand's result for the showdown: its pots (main first), and the hands that showed. */
function showdownOf(hand) {
  const shown = new Map();
  for (const s of hand.seats) if (s.hand) shown.set(s.seat, { hand: s.hand, best: s.best ?? null });
  return buildResult({ showdown: hand.seats.some((s) => s.shown), shown, pots: hand.pots ?? [] });
}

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
  let result = null; // the showdown from the hand's pots (poker/showdown.js)
  let showdown = null; // its sequence on the result step: { index, phase, stop }

  const backLink = h('a', { class: 'icon-btn rbar-back', 'aria-label': t('replay.back') }, icon('back'));
  const title = h('div', { class: 'tbar-title rbar-title' }, sk('line'));
  const shareButton = h('button', { type: 'button', class: 'icon-btn', 'aria-label': t('replay.share'), onclick: share }, icon('share'));
  const bar = h('header', { class: 'tbar rbar' }, backLink, title, shareButton);
  const stageView = createStage({ scene: () => buildScene(), label: t('replay.label') });
  const caption = h('p', { class: 'rcaption', role: 'status', 'aria-live': 'polite' });
  // Who showed what and who won which pot, in whole sentences, as the result step plays.
  const resultNote = h('p', { class: 'sr-only', role: 'status', 'aria-live': 'polite' });
  const reveal = h('p', { class: 'rreveal', hidden: true });
  const main = h('div', { class: 'rstage-col' }, stageView.el, caption, reveal, resultNote);
  const side_ = h('aside', { class: 'rside', 'aria-label': t('replay.log') });
  const body = h('div', { class: 'rmain' }, main, side_);
  const scrub = h('input', { type: 'range', class: 'rscrub ac-range', min: '0', max: '0', step: '1', value: '0', 'aria-label': t('replay.scrub'), oninput: () => seek(Number(scrub.value)) });
  const count = h('span', { class: 'rcount' });
  const play = h('button', { type: 'button', class: 'rplay', 'aria-label': t('replay.play'), onclick: toggle });
  const speedButton = h('button', { type: 'button', class: 'rspeed', 'aria-label': t('replay.speed', { speed: 1 }), onclick: cycleSpeed }, '1x');
  const logToggle = h('button', { type: 'button', class: 'rbtn rlog-toggle', 'aria-label': t('replay.showLog'), 'aria-expanded': 'false', onclick: () => ((logOpen = !logOpen), paintPane()) }, icon('list'));
  const controls = h(
    'footer',
    { class: 'rcontrols', 'aria-label': t('replay.controls') },
    h('div', { class: 'rscrub-row' }, scrub, count),
    h(
      'div',
      { class: 'rbuttons' },
      logToggle,
      h('button', { type: 'button', class: 'rbtn rfirst', 'aria-label': t('replay.first'), onclick: () => seek(0) }, icon('first')),
      h('button', { type: 'button', class: 'rbtn', 'aria-label': t('replay.previous'), 'aria-keyshortcuts': 'ArrowLeft', onclick: () => seek(index - 1) }, icon('back')),
      play,
      h('button', { type: 'button', class: 'rbtn', 'aria-label': t('replay.next'), 'aria-keyshortcuts': 'ArrowRight', onclick: () => seek(index + 1) }, icon('chevron')),
      h('button', { type: 'button', class: 'rbtn rlast', 'aria-label': t('replay.last'), onclick: () => seek(Infinity) }, icon('last')),
      speedButton,
    ),
  );
  const screen = h('div', { class: 'replay-screen' }, bar, body, controls);
  render(root, screen);
  render(stageView.center, stageSkeleton(t('replay.opening')));
  screen.classList.add('loading');
  if (document.documentElement.hasAttribute('data-club')) {
    render(title, sk('line'), sk('line'));
    render(caption, sk('line'));
    const rows = ['w-60', 'w-40', 'w-70', 'w-50', 'w-60', 'w-40'].map((width) =>
      h('div', { class: 'sk-row' }, sk('line', 'rlog-n'), sk('line', width)));
    render(side_, h('div', { class: 'pane-bar' }, sk('line', 'w-40')),
      h('div', { class: 'rlog-box' }, h('div', { class: 'rlog-street' }, sk('line', 'w-30')), rows));
  }

  // ----- words -----

  const asset = () => assetById(hand?.asset);
  const fmt = (chips) => money(chips, asset(), { mode: prefs.amounts, bigBlind: hand?.big_blind ?? 0 });
  const fmtShort = (chips) => money(chips, asset(), { mode: prefs.amounts, bigBlind: hand?.big_blind ?? 0, compact: true });
  const nameOf = (seat) => replay.seats.find((s) => s.seat === seat)?.name ?? t('common.player');
  const me = () => session.id;

  /** Who won what at the result, one line per pot winner (and uncalled chips back), from the server's pots. */
  function resultLines(frame) {
    const lines = [];
    result.steps.forEach((step, i) => {
      for (const w of step.winners) {
        lines.push({ seat: w.seat, text: t(result.steps.length > 1 && result.showdown ? (i === 0 ? 'replay.winsMain' : 'replay.winsSide') : 'replay.wins', { name: nameOf(w.seat), amount: fmt(w.amount), pot: i }), made: handFull(w.hand, w.best) });
      }
    });
    const given = Object.entries(frame.result.returns).map(([seat, amount]) => ({ seat: Number(seat), text: t('replay.returned', { amount: fmt(amount), name: nameOf(Number(seat)) }), made: '' }));
    return [...lines, ...given];
  }

  function describeFrame(frame) {
    if (frame.kind === 'deal') return t('replay.deal', { blinds: `${fmt(hand.small_blind)}/${fmt(hand.big_blind)}` });
    if (frame.kind === 'street') return t('replay.streetCards', { street: streetName(frame.street), cards: frame.board.slice(-(frame.street === 'flop' ? 3 : 1)).map(cardText).join(' ') });
    if (frame.kind === 'result') return t('replay.complete', { pot: fmt(hand.pot) });
    const a = frame.action;
    const who = nameOf(a.seat);
    switch (a.type) {
      case 'small_blind':
        return t('replay.action.small_blind', { name: who, amount: fmt(a.amount) });
      case 'big_blind':
        return t('replay.action.big_blind', { name: who, amount: fmt(a.amount) });
      case 'ante':
        return t('replay.action.ante', { name: who, amount: fmt(a.amount) });
      case 'fold':
        return t('replay.action.fold', { name: who });
      case 'check':
        return t('replay.action.check', { name: who });
      case 'call':
        return t('replay.action.call', { name: who, amount: fmt(a.amount) });
      case 'bet':
        return t('replay.action.bet', { name: who, amount: fmt(a.to) });
      case 'raise':
        return t('replay.action.raise', { name: who, amount: fmt(a.to) });
      default:
        return t('replay.action.all_in', { name: who, amount: fmt(a.to) });
    }
  }

  // ----- the felt -----

  const markClass = (mark) => (mark ? ` is-${mark}` : '');

  /** The result step plays the showdown (poker/showdown.js) from its start, whenever it is reached. */
  function syncShowdown(frame) {
    if (showdown?.index === frame.index) return;
    showdown?.stop();
    showdown = null;
    resultNote.textContent = '';
    if (frame.kind !== 'result' || !result?.steps.length) return;
    const run = { index: frame.index, phase: 0, ready: false, stop: () => {} };
    showdown = run;
    const say = (phase) => {
      resultNote.textContent = describePhase(result, phase, {
        who: (seat) => ({ name: nameOf(seat), you: replay.seats.find((x) => x.seat === seat)?.player === me() }),
        best: (seat) => hand.seats.find((x) => x.seat === seat)?.best,
        amount: (chips) => money(chips, asset(), { mode: prefs.amounts === 'bb' ? 'chips' : prefs.amounts }),
      });
    };
    run.stop = runSequence(pace(result), 0, (phase) => {
      run.phase = phase;
      if (!run.ready) return;
      stageView.paint();
      say(phase);
    });
    run.ready = true;
    say(run.phase);
  }

  function buildScene() {
    if (!replay) return null;
    const frame = replay.frames[index];
    const dealt = replay.seats;
    const mine = dealt.findIndex((s) => s.player === me());
    const start = Math.max(0, mine);
    const order = [...dealt.slice(start), ...dealt.slice(0, start)];
    const finished = frame.kind === 'result' ? frame.result : null;
    const state = finished && result ? stateAt(result, showdown?.index === frame.index ? showdown.phase : result.steps.length) : null;
    // Only cards dealt after the last painted frame animate in.
    const board = Array.from({ length: 5 }, (_, i) => (frame.board[i] === undefined ? cardSlot() : card(frame.board[i], `${i >= shownBoard ? 'board-card' : 'board-card still'}${markClass(state && boardMark(state, frame.board[i]))}`)));
    return {
      count: order.length,
      hero: mine >= 0,
      live: frame.kind !== 'result',
      board,
      pot: (state ? state.remaining : frame.pot) ? h('span', { class: 'pot' }, chipStack(state ? state.remaining : frame.pot), h('small', null, t('table.pot')), fmtShort(state ? state.remaining : frame.pot)) : null,
      seat: (k, spot) => {
        const entry = order[k];
        const st = frame.seats[entry.seat];
        const hero = entry.player === me();
        const cards = holeCards(hand, entry, frame, me());
        const faceUp = Boolean(cards && cards[0] !== null);
        const shown = state?.seats.get(entry.seat) ?? null;
        let tag = TAGS[st.last] ?? null;
        if (st.allIn && !st.folded && st.last !== null) tag = 'allin';
        if (finished) tag = st.folded ? 'fold' : null;
        return playerSeat({
          spot,
          id: entry.player,
          name: entry.name,
          stack: fmtShort(st.stack),
          stackTitle: t('amount.chips', { count: st.stack }),
          label: listFormat({ style: 'narrow', type: 'unit' }).format([hero ? t('table.seat.you', { name: entry.name }) : entry.name, t('amount.chips', { count: st.stack }), tag ? t(`table.tag.${tag}`) : null].filter(Boolean)),
          hero,
          acting: frame.actor === entry.seat && frame.kind === 'action',
          folded: st.folded,
          winner: shown?.kind === 'now' ? 'now' : shown?.kind === 'won',
          result: shown ? plateResult(shown, fmtShort) : null,
          marks: (cards ?? []).map((c) => (state && c !== null ? holeMark(state, entry.seat, c) : '')),
          showdown: faceUp && !hero,
          cards,
          tag,
          onOpen: () => openPlayer(entry.player, entry.name),
        });
      },
      chips: (k, spot) => {
        const entry = order[k];
        const st = frame.seats[entry.seat];
        const now = state?.seats.get(entry.seat);
        const pay = now?.kind === 'now' ? betChips(spot, result.showdown ? '' : `+${fmtShort(now.amount)}`, now.amount, 'bet-won') : null;
        if (pay) pay.dataset.pay = String(state.step);
        return [
          st.bet > 0 ? betChips(spot, fmtShort(st.bet), st.bet) : pay,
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
        items.push(h('li', { class: 'rlog-street', 'aria-hidden': 'true' }, streetName(street)));
      }
      let content;
      if (frame.kind === 'result') {
        items.push(h('li', { class: 'rlog-street', 'aria-hidden': 'true' }, t('replay.result')));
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
    logToggle.setAttribute('aria-label', logOpen ? t('replay.hideLog') : t('replay.showLog'));
    logToggle.classList.toggle('active', logOpen);
    if (!replay) return;
    if (side === 'log') {
      render(side_, h('div', { class: 'pane-bar' }, h('strong', null, t('replay.log')), h('span', { class: 'muted small' }, t('replay.steps', { count: replay.frames.length })), h('button', { type: 'button', class: 'icon-btn log-close', 'aria-label': t('replay.closeLog'), onclick: () => ((logOpen = false), paintPane()) }, icon('close'))), h('div', { class: 'rlog-box' }, logList));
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
      h('div', { class: 'pane-bar' }, h('button', { type: 'button', class: 'btn btn-ghost btn-sm', onclick: closePlayer }, icon('back'), t('replay.logShort')), h('strong', null, name), h('button', { type: 'button', class: 'icon-btn pane-close', 'aria-label': t('replay.close'), onclick: closePlayer }, icon('close'))),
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
    syncShowdown(frame);
    stageView.paint();
    shownBoard = frame.board.length;
    shownIndex = index;
    caption.textContent = describeFrame(frame);
    count.textContent = t('replay.count', { step: index + 1, total: replay.frames.length });
    scrub.value = String(index);
    scrub.setAttribute('aria-valuetext', t('replay.stepOf', { step: index + 1, total: replay.frames.length, text: caption.textContent }));
    vars(scrub, { fill: `${replay.frames.length > 1 ? (index / (replay.frames.length - 1)) * 100 : 100}%` });
    markLog();
    paintPlay();
  }

  function paintPlay() {
    const atEnd = index >= replay.frames.length - 1;
    play.replaceChildren(icon(playing ? 'pause' : 'play'));
    play.setAttribute('aria-label', playing ? t('replay.pause') : atEnd ? t('replay.playAgain') : t('replay.play'));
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
    speedButton.textContent = `${speed}x`;
    speedButton.setAttribute('aria-label', t('replay.speed', { speed }));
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
    const note = hand.reveal === 'all' ? t('replay.allRevealed') : revealNote();
    reveal.hidden = !note;
    reveal.textContent = note;
  }

  function revealNote() {
    if (hand.reveal_at === null || hand.reveal_at === undefined) return t('replay.hidden');
    if (hand.reveal_at <= api.serverNow()) return t('replay.public');
    return t('replay.revealedIn', { when: fmtRelative(hand.reveal_at, api.serverNow()) });
  }

  function paintHeader() {
    const stakes = `${fmt(hand.small_blind)}/${fmt(hand.big_blind)}`;
    const where = hand.tournament ? t('replay.tourneyTable', { number: hand.table_number + 1 }) : t('replay.stakes', { stakes });
    render(title, h('strong', null, t('hands.number', { number: fmtInt(hand.hand_number) })), h('span', null, t('replay.where', { where, when: fmtWhen(hand.ended_at) })));
    const to = hand.tournament ? href('tournament', hand.tournament) : href('table', hand.table);
    backLink.setAttribute('href', to);
    backLink.setAttribute('aria-label', hasNavigated() ? t('replay.back') : hand.tournament ? t('table.backToTournament') : t('replay.backToTable'));
  }

  backLink.addEventListener('click', (event) => {
    if (!hasNavigated() || event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    history.back();
  });

  async function share() {
    const url = absolute(href('hand', route.id));
    const text = t('hands.number', { number: hand?.hand_number ?? '' }).trim();
    try {
      if (navigator.share && window.matchMedia('(pointer: coarse)').matches) await navigator.share({ title: text, url });
      else {
        await navigator.clipboard.writeText(url);
        toast(t('replay.linkCopied'), { kind: 'success' });
      }
    } catch (error) {
      if (error?.name !== 'AbortError') toast(t('replay.copyBlocked'), { kind: 'error' });
    }
  }

  function winnersSummary() {
    const winners = listFormat().format((hand.winners ?? []).map((w) => t('replay.won', { name: w.name, amount: fmt(w.amount) })));
    return winners ? t('replay.sentence', { text: winners }) : '';
  }

  async function load() {
    try {
      const next = await api.fetchHand(route.id);
      const first = hand === null;
      hand = next;
      replay = buildReplay(hand);
      showdown?.stop();
      showdown = null;
      result = showdownOf(hand);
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
        title: t('replay.title', { number: hand.hand_number }),
        description: t(hand.tournament ? 'replay.descriptionTourney' : 'replay.descriptionCash', { number: hand.hand_number, blinds: `${hand.small_blind}/${hand.big_blind}`, winners: winnersSummary() }).trim(),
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
          title: notFound ? t('replay.notFound') : t('replay.failed'),
          text: notFound ? t('replay.notFoundText') : errorText(error),
          action: notFound ? h('a', { class: 'btn btn-primary', href: '/' }, t('common.backToLobby')) : h('button', { type: 'button', class: 'btn btn-primary', onclick: () => ((screen.classList.remove('failed'), render(body, main, side_), screen.classList.add('loading')), load()) }, t('common.tryAgain')),
        }),
      );
      setMeta({ title: notFound ? t('replay.notFound') : t('replay.hand'), noindex: true });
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
      showdown?.stop();
      stageView.destroy();
      playerView?.destroy();
      for (const release of releases) release();
      wide.removeEventListener('change', onWide);
      document.removeEventListener('keydown', onKey);
    },
  };
}
