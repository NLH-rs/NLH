// One occupied seat on the felt: the plate (avatar, name, stack, an optional
// turn timer), hole cards above or behind it, an action tag and a hand label.
// Shared by the live table and the replay. Tapping the plate opens the player.

import { h } from '../core/dom.js';
import { noteOf } from '../core/players.js';
import { card } from '../poker/cards.js';
import { avatar } from './components.js';

/** A small dot in the colour of the viewer's note about `player`, or null when there is no note. */
export function noteDot(player) {
  const note = noteOf(player);
  if (!note) return null;
  return h('i', { class: 'note-dot', dataset: { label: note.label ?? 'none' }, title: note.text || `Note: ${note.label}`, 'aria-hidden': 'true' });
}

/**
 * `cards`: null (none), or two entries, each a card or null for a face-down one.
 * `showdown`: the cards are tabled face up and shown larger.
 */
export function playerSeat({ spot, id, name, stack, label, hero = false, acting = false, folded = false, winner = false, sittingOut = false, showdown = false, cards = null, tag = null, handLabel = '', timer = null, onOpen = null }) {
  const classes = ['seat', hero && 'hero', acting && 'acting', folded && 'folded', winner && 'winner', sittingOut && 'sitting-out', showdown && 'showdown'].filter(Boolean).join(' ');
  return h(
    'div',
    { class: classes, vars: { x: `${spot.x}px`, y: `${spot.y}px`, w: `${spot.w}px`, h: `${spot.h}px` }, role: 'group', 'aria-label': label },
    cards ? h('div', { class: `seat-cards${hero ? ' hero-cards' : ''}` }, cards.map((c) => card(c, 'hole'))) : null,
    h(
      'button',
      { type: 'button', class: 'seat-plate', 'aria-label': `${name}: show player`, onclick: onOpen },
      h('span', { class: 'seat-avatar' }, avatar(name, id)),
      h('span', { class: 'seat-info' }, h('span', { class: 'seat-name' }, noteDot(id), name), h('span', { class: 'seat-stack' }, stack)),
      timer,
    ),
    tag ? h('span', { class: `seat-tag tag-${tag.toLowerCase().replace(/[^a-z]/g, '')}` }, tag) : null,
    handLabel ? h('span', { class: 'seat-hand' }, handLabel) : null,
  );
}
