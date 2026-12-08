// Card encoding: 0..51, suit = card / 13 (clubs, diamonds, hearts, spades), rank = card % 13 (0 = deuce, 12 = ace).
const RANKS = '23456789TJQKA';
const SUITS = 'cdhs';
export const rank = (c) => c % 13;
export const suit = (c) => Math.floor(c / 13);
export const cardStr = (c) => RANKS[rank(c)] + SUITS[suit(c)];
export const cardsStr = (cs) => (cs && cs.length ? cs.map(cardStr).join(' ') : '-');

/** Best made-hand category of 5..7 cards: 0 high card .. 8 straight flush. */
export function category(cards) {
  const counts = new Array(13).fill(0);
  const bySuit = [[], [], [], []];
  for (const c of cards) { counts[rank(c)]++; bySuit[suit(c)].push(rank(c)); }
  const straightHigh = (present) => {
    const has = (r) => present[r] > 0;
    for (let hi = 12; hi >= 4; hi--) { let ok = true; for (let k = 0; k < 5; k++) if (!has(hi - k)) { ok = false; break; } if (ok) return hi; }
    if (has(12) && has(0) && has(1) && has(2) && has(3)) return 3; // wheel
    return -1;
  };
  const flushSuit = bySuit.findIndex((s) => s.length >= 5);
  if (flushSuit >= 0) {
    const p = new Array(13).fill(0); for (const r of bySuit[flushSuit]) p[r] = 1;
    if (straightHigh(p) >= 0) return 8;
  }
  const groups = counts.filter((n) => n > 0).sort((a, b) => b - a);
  if (groups[0] === 4) return 7;
  if (groups[0] === 3 && groups[1] >= 2) return 6;
  if (flushSuit >= 0) return 5;
  if (straightHigh(counts) >= 0) return 4;
  if (groups[0] === 3) return 3;
  if (groups[0] === 2 && groups[1] === 2) return 2;
  if (groups[0] === 2) return 1;
  return 0;
}
