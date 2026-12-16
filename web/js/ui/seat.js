// One occupied seat on the felt: the plate (avatar, name, stack, an optional
// turn timer), hole cards above or behind it, an action tag and a hand label.
// Shared by the live table and the replay. Tapping the plate opens the player.
// At the live table a player with their camera on shows their video as a tile
// that fills the whole seat box: name and stack become a slim strip along its
// bottom and the hole cards small backs on its corner, so the picture is
// seen. The hero's own camera takes the avatar's circle in the plate. Neither
// grows past the box the layout reserved. A speaking player's seat glows, and a seat played by an AI
// agent carries an "AI" badge. The stack is never truncated: the plate sizes
// its text from the characters it must show (`--vc`, `--uc`).

import { h, vars } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { noteOf } from '../core/players.js';
import { card } from '../poker/cards.js';
import { placeHandLabel } from '../poker/geometry.js';
import { avatar } from './components.js';
import { icon } from './icons.js';
import { noteDot, seatNote } from './notes.js';

/**
 * `cards`: null (none), or two entries, each a card or null for a face-down one.
 * `showdown`: the cards are tabled face up and shown larger.
 * `video`: the player's camera (a playing <video>), or null.
 * `voice`: null (not in the voice chat), 'mic' (microphone on) or 'muted'.
 * `speaking`: the microphone picks up speech now.
 * `agent`: an AI agent acts for the player.
 * `stackTitle`: the exact amount, shown as a tooltip on the stack (the compact text may round).
 * `onVideo`: tapping the camera tile (e.g. to show it large).
 * `result`: what the showdown says about the seat, drawn over its plate's text
 *   (never beside it, so the seat keeps its size): null, or
 *   { kind: 'now' | 'won' | 'shown', hand, short, amount }. A winner ('now' or
 *   'won') shows the hand's name (or `hand` = "Winner" without a showdown) and
 *   the chips won; a seat that only showed gets the hand's name, muted, over its name.
 * `marks`: per hole card, 'win' (in the best five: lifted and ringed), 'dim' or ''.
 * `tag`: what the seat just did or is, as a kind (`fold`, `allin`, `nexthand`...; the text is `table.tag.<kind>`).
 * `winner`: true (won a pot) or 'now' (wins the pot on show).
 */
export function playerSeat({ spot, id, name, stack, label, acting = false, folded = false, winner = false, result = null, marks = [], sittingOut = false, showdown = false, cards = null, tag = null, handLabel = '', timer = null, onOpen = null, video = null, voice = null, speaking = false, agent = false, stackTitle = null, onVideo = null }) {
  const { hero } = spot;
  const classes = ['seat', hero && 'hero', acting && 'acting', folded && 'folded', winner && 'winner', winner === 'now' && 'winner-now', result && `has-result result-${result.kind}`, sittingOut && 'sitting-out', showdown && 'showdown', video && 'has-video', speaking && 'speaking', voice && 'voiced'].filter(Boolean).join(' ');
  const note = noteOf(id);
  const plate = h(
    'button',
    { type: 'button', class: 'seat-plate', 'aria-label': t('table.seat.open', { name }), onclick: onOpen },
    h('span', { class: 'seat-avatar' }, hero && video ? h('span', { class: 'seat-cam' }, video) : avatar(name, id)),
    h(
      'span',
      { class: 'seat-info' },
      h('span', { class: 'seat-name' }, noteDot(note, true), agent ? h('abbr', { class: 'seat-ai', title: t('table.seat.agent') }, t('table.seat.aiBadge')) : null, name),
      stackText(stack, stackTitle),
      result ? resultBadge(result) : null,
    ),
    voice ? h('span', { class: `seat-voice is-${voice}`, title: voice === 'mic' ? t('table.seat.micOn') : t('table.seat.micOff') }, icon(voice === 'mic' ? 'mic' : 'mic_off')) : null,
    timer,
  );
  return h(
    'div',
    { class: classes, vars: { x: `${spot.x}px`, y: `${spot.y}px`, w: `${spot.w}px`, h: `${spot.h}px` }, role: 'group', 'aria-label': label, dataset: { player: id } },
    video && !hero ? h('button', { type: 'button', class: 'seat-video', 'aria-label': t('table.seat.cameraLarge', { name }), onclick: onVideo }, video) : null,
    cards ? h('div', { class: `seat-cards${hero ? ' hero-cards' : ''}` }, cards.map((c, i) => card(c, `hole${marks[i] ? ` is-${marks[i]}` : ''}`))) : null,
    tag ? h('span', { class: `seat-tag tag-${tag}`, title: hero ? t(`table.tag.${tag}`) : null }, t(`table.tag.${tag}`)) : null,
    plate,
    handLabel ? h('span', { class: 'seat-hand' }, handLabel) : null,
    note ? seatNote(plate, note) : null,
  );
}

// The showdown's word over the plate's text: the hand's name (a short form on
// the narrowest seats) and, for a winner, the chips won, sized like the stack.
function resultBadge({ kind, hand, short, amount }) {
  return h(
    'span',
    { class: `seat-result is-${kind}`, 'aria-hidden': 'true' },
    h('span', { class: 'rs-hand' }, h('span', { class: 'rs-full' }, hand), short && short !== hand ? h('span', { class: 'rs-short' }, short) : null),
    amount ? h('span', { class: 'rs-amount', vars: { vc: amount.length, uc: 0 } }, amount) : null,
  );
}

// "1,965" or "12.4K", with a trailing unit ("BB", "ETH") set smaller. Text
// that is wider than its plate shrinks (see `.seat-info` in table.css), and
// the unit is dropped first on narrow seats.
function stackText(text, title) {
  const match = /^(.+?)\s+(\S+)$/.exec(text);
  const value = match ? match[1] : text;
  const unit = match ? match[2] : '';
  return h(
    'span',
    { class: 'seat-stack', title: title ?? text, vars: { vc: value.length, uc: unit ? (unit.length + 1) * 0.6 : 0 } },
    value,
    unit ? h('small', { class: 'seat-unit' }, ` ${unit}`) : null,
  );
}

// Pop animations scale a pill about its centre. Reserve its full size, plus
// any chips drawn above it, so a label still clears it after the animation.
function pillBounds(el) {
  const rect = el.getBoundingClientRect();
  const w = el.offsetWidth;
  const hh = el.offsetHeight;
  const left = rect.left + (rect.width - w) / 2;
  const top = rect.top + (rect.height - hh) / 2;
  const chip = el.querySelector('.chipstack i:last-child');
  const overhang = chip && rect.height ? Math.max(0, (rect.top - chip.getBoundingClientRect().top) * hh / rect.height) : 0;
  return { left, right: left + w, top: top - overhang, bottom: top + hh };
}

/** Keep hand names near their seats but clear of the actual bets and payouts. */
export function fitSeatHands(stage, seats, chips, center) {
  const labels = Array.from(seats.querySelectorAll('.seat-hand'));
  if (!labels.length) return;

  // Labels kept from an earlier paint carry their old nudge: start from home.
  for (const el of labels) {
    el.classList.remove('is-compact');
    el.hidden = false;
    el.style.removeProperty('--hand-dx');
    el.style.removeProperty('--hand-dy');
  }

  // Read all the rendered dimensions before updating positions. Text length
  // depends on both the hand and the user's chip/token/blind display setting.
  const bounds = stage.getBoundingClientRect();
  const blockers = [
    ...Array.from(chips.children).filter((el) => !el.dataset.ghost).map(pillBounds),
    ...Array.from(seats.querySelectorAll('.seat-plate, .seat-cards .pcard, .seat-empty, .seat-video'), (el) => el.getBoundingClientRect()),
    ...Array.from(seats.querySelectorAll('.seat-tag'), pillBounds),
    ...Array.from(center.querySelectorAll('.board, .pot-line:not(:empty)'), pillBounds),
  ];
  function fit(items) {
    const sizes = items.map((el) => ({ el, rect: el.getBoundingClientRect(), seat: el.parentElement.getBoundingClientRect() }));
    const overflow = [];
    for (const { el, rect, seat } of sizes) {
      // Allow the pill beside its seat but not across the board where it
      // could look like another player's hand.
      const reach = Math.max(44, rect.height + 16);
      const nearby = {
        left: Math.max(bounds.left, seat.left - rect.width - 8),
        right: Math.min(bounds.right, seat.right + rect.width + 8),
        top: Math.max(bounds.top, Math.min(rect.top, seat.top) - reach),
        bottom: Math.min(bounds.bottom, Math.max(rect.bottom, seat.bottom) + reach),
      };
      const pos = placeHandLabel(rect, nearby, blockers);
      if (!pos) {
        overflow.push(el);
        continue;
      }
      if (pos.x !== rect.left || pos.y !== rect.top) {
        vars(el, { 'hand-dx': `${(pos.x - rect.left).toFixed(2)}px`, 'hand-dy': `${(pos.y - rect.top).toFixed(2)}px` });
      }
      blockers.push({ left: pos.x, right: pos.x + rect.width, top: pos.y, bottom: pos.y + rect.height });
    }
    return overflow;
  }

  const compact = fit(labels);
  for (const el of compact) {
    el.classList.add('is-compact');
    // Preserve the full name on the focusable plate even if the pill truncates.
    const plate = el.parentElement.querySelector('.seat-plate');
    plate.title = el.textContent;
    plate.setAttribute('aria-description', el.textContent);
  }
  // If even one line won't fit, never cover the wager.
  for (const el of fit(compact)) el.hidden = true;
}
