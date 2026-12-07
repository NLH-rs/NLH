import { h } from './dom.js';

const RANKS = ['2', '3', '4', '5', '6', '7', '8', '9', '10', 'J', 'Q', 'K', 'A'];
const RANK_NAMES = ['Two', 'Three', 'Four', 'Five', 'Six', 'Seven', 'Eight', 'Nine', 'Ten', 'Jack', 'Queen', 'King', 'Ace'];
// Server order: suit = card / 13 in the order clubs, diamonds, hearts, spades.
const SUITS = [
  { symbol: '♣', name: 'clubs', red: false },
  { symbol: '♦', name: 'diamonds', red: true },
  { symbol: '♥', name: 'hearts', red: true },
  { symbol: '♠', name: 'spades', red: false },
];

// A face-up card, or a card back when `card` is null or undefined.
export function cardEl(card, extraClass = '') {
  if (card === null || card === undefined) {
    return h('span', { class: `card back ${extraClass}`, role: 'img', 'aria-label': 'Hidden card' });
  }
  const suit = SUITS[Math.floor(card / 13)];
  const rank = card % 13;
  return h(
    'span',
    {
      class: `card ${suit.red ? 'red' : 'black'} ${extraClass}`,
      role: 'img',
      'aria-label': `${RANK_NAMES[rank]} of ${suit.name}`,
    },
    h('span', { class: 'rank', 'aria-hidden': 'true' }, RANKS[rank]),
    h('span', { class: 'suit', 'aria-hidden': 'true' }, suit.symbol),
  );
}

export function emptyCard() {
  return h('span', { class: 'card empty', 'aria-hidden': 'true' });
}
