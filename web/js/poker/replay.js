// Turns a recorded hand (GET /v1/hands/{id}) into frames a replay can step
// through: the deal, every blind and action, each street's cards, and the
// result. Pure data in, pure data out: no DOM, no money formatting (the screen
// words the frames), so it can be tested on its own.

const STREETS = ['preflop', 'flop', 'turn', 'river'];

/**
 * A frame is the whole table after one event:
 *   kind      'deal' | 'action' | 'street' | 'result'
 *   street    the street in play
 *   action    the recorded action (kind 'action')
 *   board     community cards shown so far
 *   pot       chips in the pot (the bets in front of seats included)
 *   seats     by seat index: { stack, bet, folded, allIn, last }
 *   actor     seat that just acted, or null
 *   result    (kind 'result') { payouts: {seat: chips}, returns: {seat: chips}, handNames: {seat: label}, showdown }
 */
export function buildReplay(hand) {
  const dealt = [...hand.seats].sort((a, b) => a.seat - b.seat);
  const state = new Map(dealt.map((s) => [s.seat, { stack: s.stack, bet: 0, committed: 0, folded: false, allIn: false, last: null }]));
  const frames = [];
  let board = [];
  let pot = 0;
  let street = 'preflop';

  const snapshot = (kind, extra = {}) => {
    const seats = {};
    for (const [seat, st] of state) seats[seat] = { ...st };
    frames.push({ index: frames.length, kind, street, board: [...board], pot, seats, actor: null, ...extra });
  };

  snapshot('deal');

  /** Moves to `target`, dealing every street on the way (an all-in runout skips actions). */
  const advanceTo = (target) => {
    while (STREETS.indexOf(street) < STREETS.indexOf(target)) {
      street = STREETS[STREETS.indexOf(street) + 1];
      const cards = hand.streets?.[street];
      if (!cards) break;
      for (const st of state.values()) {
        st.bet = 0;
        st.last = st.folded ? 'fold' : null;
      }
      board = [...board, ...cards];
      snapshot('street');
    }
  };

  for (const action of hand.actions) {
    advanceTo(action.street);
    const st = state.get(action.seat);
    st.stack -= action.amount;
    st.committed += action.amount;
    st.bet = action.to;
    st.last = action.type;
    if (action.type === 'fold') st.folded = true;
    if (st.stack === 0 && action.type !== 'fold') st.allIn = true;
    pot = action.pot;
    snapshot('action', { action, actor: action.seat });
  }
  for (const s of ['flop', 'turn', 'river']) if (hand.streets?.[s]) advanceTo(s);

  // The result: pots paid out, an uncalled bet back to its owner, bets swept in.
  const payouts = {};
  const handNames = {};
  for (const p of hand.pots) {
    for (const w of p.winners) {
      payouts[w.seat] = (payouts[w.seat] ?? 0) + w.amount;
      if (w.hand && !handNames[w.seat]) handNames[w.seat] = w.hand;
    }
  }
  const contested = hand.pots.reduce((sum, p) => sum + p.amount, 0) + (hand.rake ?? 0);
  const returns = {};
  if (pot > contested) {
    const [owner] = [...state].sort(([, a], [, b]) => b.committed - a.committed)[0];
    returns[owner] = pot - contested;
  }
  for (const [seat, st] of state) {
    st.bet = 0;
    st.stack += (payouts[seat] ?? 0) + (returns[seat] ?? 0);
  }
  const showdown = hand.seats.some((s) => s.shown);
  if (showdown) street = 'showdown';
  pot = 0;
  snapshot('result', { result: { payouts, returns, handNames, showdown } });
  return { seats: dealt, frames };
}

/**
 * The hole cards to draw for `seat` in `frame`: two cards, two backs (null),
 * or null for nothing. The server returns cards only when the viewer may see
 * them (their own, those tabled at showdown, everyone's once `reveal` is
 * 'all'); the replay keeps what was tabled for the showdown frame, as it was
 * at the table, and shows everything else from the deal.
 */
export function holeCards(hand, seat, frame, me) {
  const st = frame.seats[seat.seat];
  const own = me !== null && seat.player === me;
  let cards = [null, null];
  if (seat.cards) {
    if (own || hand.reveal === 'all' || (seat.shown && frame.kind === 'result')) cards = seat.cards;
  }
  // A folded hand is mucked: only the viewer's own, or a fully revealed one, stays on view.
  if (st.folded && cards[0] === null) return null;
  if (st.folded && !own && hand.reveal !== 'all') return null;
  return cards;
}
