// Table motion: cards flying out of the dealer's hand and turning over, bets
// sweeping into the pot, the pot sliding to the winners. Everything is the Web
// Animations API on transform and opacity only (compositor friendly, no layout)
// and every helper is a no-op or a plain fade under prefers-reduced-motion.
// The elements are already in their final place; each helper animates *from*
// somewhere else (`fill: 'backwards'` hides the wait for a stagger delay).

import { h } from '../core/dom.js';
import { brandMark } from './brand.js';

const EASE = 'cubic-bezier(.2, .8, .2, 1)';
const query = window.matchMedia('(prefers-reduced-motion: reduce)');

export const reduced = () => query.matches;

/** The middle of an element's box, in viewport coordinates. */
export function centerOf(el) {
  const r = el.getBoundingClientRect();
  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
}

/** Moves `el` from the viewport point `from` to where it is, growing as it goes. */
export function fly(el, from, { delay = 0, duration = 420, scale = 0.6 } = {}) {
  if (reduced()) return el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 200, delay: Math.min(delay, 200), easing: 'ease-out', fill: 'backwards' });
  const to = centerOf(el);
  const dx = from.x - to.x;
  const dy = from.y - to.y;
  return el.animate(
    [
      { transform: `translate(${dx}px, ${dy}px) scale(${scale})`, opacity: 0 },
      { opacity: 1, offset: 0.2 },
      { transform: 'none', opacity: 1 },
    ],
    { delay, duration, easing: EASE, fill: 'backwards' },
  );
}

/**
 * Turns a face-up card over: a card back covers it until the card is edge-on,
 * then it is the face. The cover is removed when the turn ends.
 */
export function flip(el, { delay = 0, duration = 340 } = {}) {
  if (reduced()) return;
  const cover = h('span', { class: 'pcard-cover', 'aria-hidden': 'true' }, brandMark({ className: 'pcard-back-mark' }));
  el.append(cover);
  el.animate([{ scale: '1 1' }, { scale: '0 1', offset: 0.5 }, { scale: '1 1' }], { delay, duration, easing: 'ease-in-out', fill: 'backwards' });
  const done = cover.animate([{ opacity: 1 }, { opacity: 1, offset: 0.5 }, { opacity: 0, offset: 0.5 }, { opacity: 0 }], { delay, duration, easing: 'linear', fill: 'both' });
  const remove = () => cover.remove();
  done.onfinish = remove;
  done.oncancel = remove;
  // A hidden tab pauses the clock; never leave a cover over a face.
  setTimeout(remove, delay + duration + 600);
}

/** A removed element (kept as a ghost) slides to `to` and fades; `to` null just fades. */
export function sweep(el, to, { delay = 0, duration = 420 } = {}) {
  const move = to && !reduced();
  let keyframes;
  if (move) {
    const from = centerOf(el);
    keyframes = [{ transform: 'none', opacity: 1 }, { opacity: 1, offset: 0.7 }, { transform: `translate(${to.x - from.x}px, ${to.y - from.y}px) scale(.5)`, opacity: 0 }];
  } else keyframes = [{ opacity: 1 }, { opacity: 0 }];
  const animation = el.animate(keyframes, { delay, duration: move ? duration : 220, easing: move ? EASE : 'ease-out', fill: 'forwards' });
  const remove = () => el.remove();
  animation.onfinish = remove;
  animation.oncancel = remove;
  setTimeout(remove, delay + duration + 600);
}

/** A short pulse, e.g. the pot when chips arrive. */
export function bump(el, { delay = 0 } = {}) {
  if (reduced()) return;
  el.animate([{ transform: 'scale(1.14)' }, { transform: 'none' }], { delay, duration: 280, easing: EASE });
}
