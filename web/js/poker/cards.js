// Card faces. Server cards are integers 0..51: suit = card / 13 (clubs,
// diamonds, hearts, spades), rank = card % 13 (0 = deuce .. 12 = ace).

import { h } from '../core/dom.js';
import { brandMark } from '../ui/brand.js';

export const RANKS = ['2', '3', '4', '5', '6', '7', '8', '9', '10', 'J', 'Q', 'K', 'A'];
const RANK_NAMES = ['two', 'three', 'four', 'five', 'six', 'seven', 'eight', 'nine', 'ten', 'jack', 'queen', 'king', 'ace'];
const SUITS = [
  { symbol: '♣', name: 'clubs', key: 'c' },
  { symbol: '♦', name: 'diamonds', key: 'd' },
  { symbol: '♥', name: 'hearts', key: 'h' },
  { symbol: '♠', name: 'spades', key: 's' },
];

/** Combines the rank and suit symbol for captions. */
export const cardText = (card) => `${RANKS[card % 13]}${SUITS[Math.floor(card / 13)].symbol}`;

export const cardName = (card) => `${RANK_NAMES[card % 13]} of ${SUITS[Math.floor(card / 13)].name}`;

/** A face-up card, or a card back for null/undefined. */
export function card(value, className = '') {
  if (value === null || value === undefined) {
    return h('span', { class: `pcard pcard-back ${className}`, role: 'img', 'aria-label': 'Face-down card' }, brandMark({ className: 'pcard-back-mark' }));
  }
  const suit = SUITS[Math.floor(value / 13)];
  const rank = RANKS[value % 13];
  return h(
    'span',
    { class: `pcard suit-${suit.key} ${className}`, role: 'img', 'aria-label': cardName(value), dataset: { card: String(value) } },
    h('span', { class: 'pcard-index', 'aria-hidden': 'true' }, h('b', null, rank), h('i', null, suit.symbol)),
    h('span', { class: 'pcard-pip', 'aria-hidden': 'true' }, suit.symbol),
  );
}

/** An empty place on the board. */
export const cardSlot = () => h('span', { class: 'pcard pcard-slot', 'aria-hidden': 'true' });
