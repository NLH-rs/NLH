// The felt: rail, felt, the room's brand, board, pot, seats and chips, laid
// out by `poker/geometry.js` so nothing overlaps at any size. Shared by the
// live table and the hand replay. Each supplies a `scene()` that says what to
// put on it, and the stage paints that whenever it changes size or is asked to.
//
// scene() -> null | {
//   count   number of seat slots (2..9), in screen order, slot 0 at the bottom
//   hero    the viewer sits in slot 0 (bigger box, cards above the plate)
//   seat(k, spot)   the element of slot k, or null
//   chips(k, spot)  elements in front of slot k (bets, the dealer button)
//   board   five card elements (or slots), or null for no board
//   pot     the pot element, or null
//   result  text under the board
//   live    a hand is in progress (dims the brand)
// }

import { h, render, vars } from '../core/dom.js';
import { roomSite } from '../core/room.js';
import { feltPath, layoutTable } from '../poker/geometry.js';
import { brandMark, ENGINE_NAME, roomName, roomTagline } from './brand.js';
import { fitSeatHands } from './seat.js';

const SVG = 'http://www.w3.org/2000/svg';

function svgNode(tag, attributes = {}) {
  const el = document.createElementNS(SVG, tag);
  for (const [key, value] of Object.entries(attributes)) el.setAttribute(key, value);
  return el;
}

function svgFelt(w, hgt, felt, rail) {
  const outer = feltPath(felt.cx, felt.cy, felt.a + rail * 0.55, felt.b + rail * 0.55, felt.n);
  const inner = feltPath(felt.cx, felt.cy, felt.a - rail * 0.5, felt.b - rail * 0.5, felt.n);
  const line = feltPath(felt.cx, felt.cy, (felt.a - rail * 0.5) * 0.8, (felt.b - rail * 0.5) * 0.74, felt.n);
  const svg = svgNode('svg', { viewBox: `0 0 ${w} ${hgt}`, class: 'felt-svg' });
  const grad = svgNode('radialGradient', { id: 'felt-grad', cx: '50%', cy: '45%', r: '65%' });
  for (const [offset, cls] of [['0%', 'felt-stop-hi'], ['70%', 'felt-stop-mid'], ['100%', 'felt-stop-lo']]) grad.append(svgNode('stop', { offset, class: cls }));
  svg.append(svgNode('defs'));
  svg.firstChild.append(grad);
  svg.append(
    svgNode('path', { d: outer, class: 'rail-shadow' }),
    svgNode('path', { d: outer, class: 'rail', 'stroke-width': String(rail * 1.1) }),
    svgNode('path', { d: outer, class: 'rail-shine', 'stroke-width': String(Math.max(1, rail * 0.12)) }),
    svgNode('path', { d: inner, class: 'felt' }),
    svgNode('path', { d: line, class: 'felt-line' }),
  );
  return svg;
}

/** The room's brand for the middle of the felt: mark, name, site and the engine. */
function feltBrand(felt) {
  const name = roomName();
  const site = roomSite();
  const credit = name.trim().toUpperCase() === ENGINE_NAME ? roomTagline() : `Powered by ${ENGINE_NAME}`;
  return h(
    'div',
    { class: 'felt-brand measuring', 'aria-hidden': 'true', vars: { x: `${felt.cx}px`, y: `${felt.cy}px` } },
    brandMark(),
    h('span', { class: 'fb-name' }, name),
    site ? h('span', { class: 'fb-site' }, site) : null,
    credit ? h('span', { class: 'fb-tag' }, credit) : null,
  );
}

/** The free rectangle around the felt's centre that no seat box reaches. */
function brandArea({ felt, seatBounds }) {
  let halfW = felt.a * 0.78;
  let halfH = felt.b * 0.64;
  for (const seat of seatBounds) {
    const dx = Math.abs(seat.x - felt.cx) - seat.w / 2 - 10;
    const dy = Math.abs(seat.y - felt.cy) - seat.h / 2 - 10;
    if (dx >= halfW || dy >= halfH) continue;
    // Give up whichever side keeps the larger area.
    if (Math.max(0, dx) * halfH >= halfW * Math.max(0, dy)) halfW = Math.max(0, dx);
    else halfH = Math.max(0, dy);
  }
  return { w: halfW * 2, h: halfH * 2 };
}

/** Scales the brand (its unit --u) to fill the free area without crossing the rail. */
function fitBrand(el, geo) {
  const area = brandArea(geo);
  const w = el.offsetWidth;
  const hh = el.offsetHeight;
  if (!w || !hh) return;
  const u = 10 * Math.min(area.w / w, area.h / hh);
  el.hidden = u < 2.6;
  vars(el, { u: `${Math.min(15, u).toFixed(2)}px` });
  el.classList.remove('measuring');
}

/** A little stack of chips for a bet or the pot. */
export function chipStack(amount) {
  const count = Math.min(4, Math.max(1, Math.floor(Math.log10(Math.max(1, amount)))));
  return h('span', { class: 'chipstack', dataset: { n: String(count) } }, Array.from({ length: count }, () => h('i')));
}

/** A chip stack with its amount, placed at `spot` (a seat's `bet` anchor). */
export const betChips = (spot, text, amount, className = '') =>
  h('div', { class: `bet ${className}`.trim(), vars: { x: `${spot.bet.x}px`, y: `${spot.bet.y}px` } }, chipStack(amount), h('span', null, text));

/** The dealer button at a seat's `button` anchor. */
export const dealerButton = (spot) => h('div', { class: 'dealer', vars: { x: `${spot.button.x}px`, y: `${spot.button.y}px` }, title: 'Dealer' }, 'D');

export function createStage({ scene, label = 'Poker table' }) {
  const feltSvg = h('div', { class: 'felt-layer', 'aria-hidden': 'true' });
  const center = h('div', { class: 'felt-center' });
  const seatsLayer = h('div', { class: 'seats-layer' });
  const chipsLayer = h('div', { class: 'chips-layer', 'aria-hidden': 'true' });
  const el = h('section', { class: 'stage', 'aria-label': label }, feltSvg, center, chipsLayer, seatsLayer);

  function paint() {
    const w = el.clientWidth;
    const hgt = el.clientHeight;
    const s = scene();
    if (!s || w < 50 || hgt < 50) return;
    const geo = layoutTable(w, hgt, Math.max(2, s.count), { hero: s.hero });
    const { felt, board } = geo;

    const rail = Math.max(10, Math.min(22, Math.min(w, hgt) * 0.035));
    render(feltSvg, svgFelt(w, hgt, felt, rail));

    const brand = feltBrand(felt);
    render(
      center,
      brand,
      h(
        'div',
        { class: 'board-wrap', vars: { x: `${board.x}px`, y: `${board.y}px`, cw: `${board.cardW}px` } },
        h('div', { class: 'pot-line' }, s.pot),
        s.board ? h('div', { class: 'board', role: 'group', 'aria-label': 'Board' }, s.board) : null,
        s.result ? h('p', { class: 'result', role: 'status' }, s.result) : null,
      ),
    );
    fitBrand(brand, geo);
    el.classList.toggle('hand-on', Boolean(s.live));

    render(seatsLayer, geo.seats.slice(0, s.count).map((spot, k) => s.seat(k, spot)));
    render(chipsLayer, geo.seats.slice(0, s.count).map((spot, k) => s.chips(k, spot)));
    vars(el, { sw: `${geo.seatW}px`, cw: `${board.cardW}px` });
    el.classList.toggle('portrait', geo.portrait);
    fitSeatHands(el, seatsLayer, chipsLayer, center);
  }

  const resize = new ResizeObserver(paint);
  resize.observe(el);
  return { el, center, paint, destroy: () => resize.disconnect() };
}
