// How a finished hand is shown, from the server's data alone (no hand is ever
// evaluated here): the pots in order (main first), who won each with which five
// cards, and a timeline that steps through them. Pure data and timers, no DOM,
// shared by the live table and the replay.
//
//   result  = buildResult({ showdown, shown, pots })
//   state   = stateAt(result, phase)       what the felt shows in a phase
//   offsets = schedule(result)             when each phase starts, in ms
//   stop    = runSequence(offsets, elapsed, onPhase)
//
// Phases: 0 turns the tabled hands over (hand names on every seat that
// showed), then 1..n spotlights pot 1..n: its winners' best five cards lit,
// everything else dimmed, its chips on their way, the winner's badge. The last
// pot's phase stays until the next hand. A hand won without a showdown has one
// phase, with nothing to reveal.

import { t } from '../core/i18n.js';

/** The categories, weakest first. */
export const CATEGORIES = ['high_card', 'pair', 'two_pair', 'three_of_a_kind', 'straight', 'flush', 'full_house', 'four_of_a_kind', 'straight_flush'];

/**
 * `shown`: Map of seat -> { hand, best } for the seats that tabled their cards.
 * `pots`: [{ amount, winners: [{ seat, amount, hand, best }] }], main pot first.
 * A hand without a showdown is one step: what each winner took in all.
 */
export function buildResult({ showdown, shown, pots }) {
  const awarded = pots.filter((pot) => pot.winners?.length);
  let steps;
  if (showdown) {
    steps = awarded.map((pot) => ({ amount: pot.amount, winners: pot.winners.map(({ seat, amount, hand, best }) => ({ seat, amount, hand: hand ?? null, best: best ?? null })) }));
  } else {
    const won = new Map();
    for (const pot of awarded) for (const w of pot.winners) won.set(w.seat, (won.get(w.seat) ?? 0) + w.amount);
    steps = won.size ? [{ amount: [...won.values()].reduce((a, b) => a + b, 0), winners: [...won].map(([seat, amount]) => ({ seat, amount, hand: null, best: null })) }] : [];
  }
  return { showdown: Boolean(showdown) && steps.length > 0, shown: shown ?? new Map(), steps };
}

/** The phase the sequence ends in (and stays in): the last pot. */
export const lastPhase = (result) => result.steps.length;

/**
 * What the felt shows in `phase`:
 *   step     index of the pot being shown, -1 before the first
 *   lit      Set of the cards of the active winners' best hands (null: nothing is lit)
 *   best     Map of seat -> Set of that winner's own best cards, for the active pot
 *   seats    Map of seat -> { kind: 'now' | 'won' | 'shown', hand, amount, total }
 *            'now' wins the active pot, 'won' took an earlier one, 'shown' only showed
 *   remaining chips still in the middle (pots not yet paid)
 */
export function stateAt(result, phase) {
  const step = Math.min(phase, result.steps.length) - 1;
  const seats = new Map();
  for (const [seat, { hand }] of result.shown) seats.set(seat, { kind: 'shown', hand, amount: 0, total: 0 });
  const totals = new Map();
  for (let i = 0; i <= step; i += 1) {
    for (const w of result.steps[i].winners) {
      totals.set(w.seat, (totals.get(w.seat) ?? 0) + w.amount);
      seats.set(w.seat, { kind: i === step ? 'now' : 'won', hand: w.hand, amount: i === step ? w.amount : 0, total: totals.get(w.seat) });
    }
  }
  let lit = null;
  const best = new Map();
  if (result.showdown && step >= 0) {
    lit = new Set();
    for (const w of result.steps[step].winners) {
      if (!w.best) continue;
      best.set(w.seat, new Set(w.best));
      for (const card of w.best) lit.add(card);
    }
  }
  // Hands stored before `best` existed name winners but cannot light cards.
  if (lit?.size === 0) lit = null;
  let remaining = 0;
  for (let i = Math.max(0, step + 1); i < result.steps.length; i += 1) remaining += result.steps[i].amount;
  return { phase, step, lit, best, seats, remaining };
}

/** 'win' for a card of the active winners' best five, 'dim' for the rest, '' while nothing is lit. */
export function boardMark(state, card) {
  if (!state?.lit) return '';
  return state.lit.has(card) ? 'win' : 'dim';
}

/** The same for a seat's hole card: lit only in the best five of a seat that wins the active pot. */
export function holeMark(state, seat, card) {
  if (!state?.lit || card === null || card === undefined) return '';
  return state.best.get(seat)?.has(card) ? 'win' : 'dim';
}

// ----- time ------------------------------------------------------------------------

/** The server's showdown pause, `games.showdown_delay_ms`, and what it adds per extra pot. */
const BASE = 5000;
const PER_POT = 1000;
const INTRO = 900;
const TAIL = 400;
const MIN_STEP = 1400;

/**
 * When each phase starts, in ms after the hand ended, so the whole sequence
 * ends with the server's pause (5 s, and 1 s more for every pot beyond the
 * first): the hands turn over, then every pot gets an equal share.
 */
export function schedule(result) {
  const n = result.steps.length;
  if (!result.showdown) return n ? [0, 0] : [0];
  const budget = BASE + PER_POT * (n - 1);
  const step = Math.max(MIN_STEP, (budget - INTRO - TAIL) / n);
  return [0, ...result.steps.map((_, i) => INTRO + i * step)];
}

/** The last phase that has started `elapsed` ms after the hand ended. */
export function phaseAt(offsets, elapsed) {
  let phase = 0;
  offsets.forEach((at, i) => {
    if (at <= elapsed) phase = i;
  });
  return phase;
}

/**
 * Plays the phases from the one that `elapsed` ms into the hand falls in:
 * `onPhase(phase)` is called at once for it, then as each next one starts.
 * Returns a function that stops it.
 */
export function runSequence(offsets, elapsed, onPhase) {
  let timer = 0;
  const origin = performance.now() - Math.max(0, elapsed);
  const go = (phase) => {
    onPhase(phase);
    const next = offsets[phase + 1];
    if (next !== undefined) timer = setTimeout(() => go(phase + 1), Math.max(0, next - (performance.now() - origin)));
  };
  go(phaseAt(offsets, elapsed));
  return () => clearTimeout(timer);
}

// ----- words -----------------------------------------------------------------------

const rankOf = (card) => card % 13;

/** The short name of a category for a badge: "Two pair". */
export const handName = (category) => t(`table.hand.${category}`);

/** Its short form for the narrowest seats ("Trips"), or the name itself. */
export const handShort = (category) => t(`table.handShort.${category}`);

/** The name of a rank as it is said alone ("Ace", singular) or in the plural ("Aces"). */
const rankOne = (card) => t(`table.rank.one.${rankOf(card)}`);
const rankMany = (card) => t(`table.rank.many.${rankOf(card)}`);

/**
 * The whole name of a hand, from the category and its five cards (most
 * significant first): "Two pair, Kings and Tens", "Straight, Nine high".
 */
export function handFull(category, best) {
  if (!category) return '';
  if (!best?.length) return handName(category);
  switch (category) {
    case 'straight_flush':
      return rankOf(best[0]) === 12 ? t('table.handFull.royal_flush') : t('table.handFull.straight_flush', { rank: rankOne(best[0]) });
    case 'four_of_a_kind':
    case 'three_of_a_kind':
    case 'pair':
      return t(`table.handFull.${category}`, { rank: rankMany(best[0]) });
    case 'full_house':
      return t('table.handFull.full_house', { three: rankMany(best[0]), two: rankMany(best[3]) });
    case 'two_pair':
      return t('table.handFull.two_pair', { high: rankMany(best[0]), low: rankMany(best[2]) });
    default:
      return t(`table.handFull.${category}`, { rank: rankOne(best[0]) });
  }
}

/** What a seat's plate says in a phase: the hand's name and, for a winner, the chips won so far. */
export function plateResult({ kind, hand, total }, fmt) {
  if (kind === 'shown') return { kind, hand: handName(hand), short: handShort(hand) };
  return { kind, hand: hand ? handName(hand) : t('table.winner'), short: hand ? handShort(hand) : null, amount: `+${fmt(total)}` };
}

/**
 * The phase as whole sentences for screen readers: who shows what (phase 0),
 * then who wins each pot. `who` gives { name, you } of a seat, `best` the five
 * cards a seat showed, `amount` formats chips.
 */
export function describePhase(result, phase, { who, best, amount }) {
  const lines = [];
  if (phase === 0) {
    for (const [seat, { hand }] of result.shown) {
      const { name, you } = who(seat);
      lines.push(t(you ? 'table.say.youShow' : 'table.say.shows', { name, hand: handFull(hand, best(seat)) }));
    }
    return lines.join(' ');
  }
  const step = Math.min(phase, result.steps.length) - 1;
  const family = !result.showdown ? 'Folded' : result.steps.length === 1 ? 'Single' : step === 0 ? 'Main' : 'Side';
  for (const w of result.steps[step].winners) {
    const { name, you } = who(w.seat);
    lines.push(t(`table.say.${you ? 'youWin' : 'wins'}${family}`, { name, amount: amount(w.amount), hand: handFull(w.hand, w.best), pot: step }));
  }
  return lines.join(' ');
}
