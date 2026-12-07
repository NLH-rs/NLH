// Names the best five-card poker hand in 5 to 7 cards ("Two Pair, Kings and
// Sevens"). Used to label the hero's hand and showdown winners; the server
// remains the only authority on who wins.

const NAMES = ['Twos', 'Threes', 'Fours', 'Fives', 'Sixes', 'Sevens', 'Eights', 'Nines', 'Tens', 'Jacks', 'Queens', 'Kings', 'Aces'];
const SINGLE = ['Two', 'Three', 'Four', 'Five', 'Six', 'Seven', 'Eight', 'Nine', 'Ten', 'Jack', 'Queen', 'King', 'Ace'];

// Score of exactly five cards: [category, ...tiebreak ranks], compared lexicographically.
function score5(cards) {
  const ranks = cards.map((c) => c % 13).sort((a, b) => b - a);
  const suits = cards.map((c) => Math.floor(c / 13));
  const flush = suits.every((x) => x === suits[0]);
  const unique = [...new Set(ranks)];
  let straightHigh = -1;
  if (unique.length === 5) {
    if (ranks[0] - ranks[4] === 4) straightHigh = ranks[0];
    else if (ranks[0] === 12 && ranks[1] === 3) straightHigh = 3; // wheel: A-2-3-4-5
  }
  const counts = new Map();
  for (const r of ranks) counts.set(r, (counts.get(r) ?? 0) + 1);
  const groups = [...counts.entries()].sort((a, b) => b[1] - a[1] || b[0] - a[0]);
  const shape = groups.map((g) => g[1]).join('');
  const order = groups.map((g) => g[0]);
  if (flush && straightHigh >= 0) return [8, straightHigh];
  if (shape === '41') return [7, ...order];
  if (shape === '32') return [6, ...order];
  if (flush) return [5, ...ranks];
  if (straightHigh >= 0) return [4, straightHigh];
  if (shape === '311') return [3, ...order];
  if (shape === '221') return [2, ...order];
  if (shape === '2111') return [1, ...order];
  return [0, ...ranks];
}

const better = (a, b) => {
  for (let i = 0; i < Math.max(a.length, b.length); i += 1) {
    if ((a[i] ?? -1) !== (b[i] ?? -1)) return (a[i] ?? -1) > (b[i] ?? -1);
  }
  return false;
};

/** Best score over every five-card subset, or null with fewer than 5 cards. */
export function bestHand(cards) {
  if (cards.length < 5) return null;
  let best = null;
  const n = cards.length;
  for (let a = 0; a < n; a += 1)
    for (let b = a + 1; b < n; b += 1)
      for (let c = b + 1; c < n; c += 1)
        for (let d = c + 1; d < n; d += 1)
          for (let e = d + 1; e < n; e += 1) {
            const sc = score5([cards[a], cards[b], cards[c], cards[d], cards[e]]);
            if (!best || better(sc, best)) best = sc;
          }
  return best;
}

export function describe(scoreValue) {
  const [cat, a, b] = scoreValue;
  switch (cat) {
    case 8:
      return a === 12 ? 'Royal Flush' : `Straight Flush, ${SINGLE[a]} high`;
    case 7:
      return `Four of a Kind, ${NAMES[a]}`;
    case 6:
      return `Full House, ${NAMES[a]} over ${NAMES[b]}`;
    case 5:
      return `Flush, ${SINGLE[a]} high`;
    case 4:
      return `Straight, ${SINGLE[a]} high`;
    case 3:
      return `Three of a Kind, ${NAMES[a]}`;
    case 2:
      return `Two Pair, ${NAMES[a]} and ${NAMES[b]}`;
    case 1:
      return `Pair of ${NAMES[a]}`;
    default:
      return `${SINGLE[a]} high`;
  }
}

/**
 * A label for what `hole` makes with `board`: the made hand from the flop
 * on; before it, a pocket pair or the two cards.
 */
export function handLabel(hole, board) {
  if (!hole || hole.length < 2 || hole.some((c) => c === null || c === undefined)) return '';
  const all = [...hole, ...(board ?? [])];
  if (all.length >= 5) return describe(bestHand(all));
  const [x, y] = hole.map((c) => c % 13).sort((p, q) => q - p);
  if (x === y) return `Pocket ${NAMES[x]}`;
  const suited = Math.floor(hole[0] / 13) === Math.floor(hole[1] / 13);
  return `${SINGLE[x]}-${SINGLE[y]}${suited ? ' suited' : ''}`;
}
