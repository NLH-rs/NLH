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
//   board   five card elements (or slots), or null for no board. A card
//           marked `is-win` or `is-dim` (the showdown) changes in place
//   pot     the pot element, or null
//   info    the table's own line under the brand (name, stakes, size), or
//           null for the engine credit
// }
//
// `corners` reserves a square in each top corner of the stage for controls
// that float over it (the table's back and menu buttons): no seat is laid out
// under them, so they never cover a player.

import { h, render, vars } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { roomSite } from '../core/room.js';
import { feltPath, layoutTable } from '../poker/geometry.js';
import { brandMark, ENGINE_NAME, roomName, roomTagline } from './brand.js';
import { bump, centerOf, flip, fly, sweep } from './motion.js';
import { fitSeatHands } from './seat.js';

const SVG = 'http://www.w3.org/2000/svg';

function svgNode(tag, attributes = {}) {
  const el = document.createElementNS(SVG, tag);
  for (const [key, value] of Object.entries(attributes)) el.setAttribute(key, value);
  return el;
}

/**
 * The velvet's nap: a tiny tile of fine dark and light speckle (SVG turbulence,
 * rasterised once by the browser and repeated), laid over the felt's colour at
 * low opacity. Static, so it costs nothing while cards and chips move.
 */
const NAP_TILE = 96;
const NAP = `data:image/svg+xml,${encodeURIComponent(
  `<svg xmlns="http://www.w3.org/2000/svg" width="${NAP_TILE}" height="${NAP_TILE}">` +
    [['0', 3, -1.15, 7], ['1', 3, -1.3, 23]]
      .map(([tone, gain, bias, seed], i) => `<filter id="n${i}" x="0" y="0" width="100%" height="100%"><feTurbulence type="fractalNoise" baseFrequency=".85" numOctaves="2" seed="${seed}" stitchTiles="stitch"/><feColorMatrix values="0 0 0 0 ${tone} 0 0 0 0 ${tone} 0 0 0 0 ${tone} ${gain} 0 0 0 ${bias}"/></filter><rect width="100%" height="100%" filter="url(#n${i})"/>`)
      .join('') +
    '</svg>',
)}`;

/** The rail's wood grain: thin streaks along the rail, as offsets (in rail widths) from the felt's edge. */
const GRAIN = [
  { at: -0.12, width: 0.9, dash: '70 22 14 40 120 18 26 64', tone: 'd' },
  { at: 0.12, width: 1.1, dash: '150 30 40 16 90 52', tone: 'l' },
  { at: 0.36, width: 0.8, dash: '46 12 190 26 24 70', tone: 'd' },
  { at: 0.6, width: 1.2, dash: '110 40 20 90 60 24', tone: 'l' },
  { at: 0.84, width: 0.9, dash: '34 16 130 20 80 46 18 60', tone: 'd' },
  { at: 1.04, width: 0.7, dash: '200 34 60 22', tone: 'l' },
];

function gradient(tag, id, attributes, stops) {
  const el = svgNode(tag, { id, ...attributes });
  for (const [offset, cls, opacity] of stops) el.append(svgNode('stop', { offset, class: cls, ...(opacity === undefined ? {} : { 'stop-opacity': opacity }) }));
  return el;
}

/**
 * The felt: a wooden rail (lit from above: a body gradient, grain, a rim, a
 * bevel highlight on its outer edge and a soft lip where it meets the cushion)
 * around the felt with its velvet nap and an inner line. Drawn as vector
 * shapes once per size; every colour comes from tokens (css/table.css).
 */
function svgFelt(w, hgt, felt, rail) {
  const { cx, cy, a, b, n } = felt;
  const outer = feltPath(cx, cy, a + rail * 0.55, b + rail * 0.55, n);
  const inner = feltPath(cx, cy, a - rail * 0.5, b - rail * 0.5, n);
  const line = feltPath(cx, cy, (a - rail * 0.5) * 0.8, (b - rail * 0.5) * 0.74, n);
  const lip = feltPath(cx, cy, a - rail * 0.5 + 1.5, b - rail * 0.5 + 1.5, n);
  const edge = feltPath(cx, cy, a + rail * 1.1 - 0.6, b + rail * 1.1 - 0.6, n);
  const svg = svgNode('svg', { viewBox: `0 0 ${w} ${hgt}`, class: 'felt-svg' });
  const defs = svgNode('defs');
  defs.append(
    gradient('radialGradient', 'felt-grad', { cx: '50%', cy: '45%', r: '65%' }, [['0%', 'felt-stop-hi'], ['70%', 'felt-stop-mid'], ['100%', 'felt-stop-lo']]),
    gradient('linearGradient', 'wood-grad', { x1: '0', y1: '0', x2: '0', y2: String(hgt), gradientUnits: 'userSpaceOnUse' }, [['0%', 'wood-stop-hi'], ['38%', 'wood-stop-mid'], ['100%', 'wood-stop-lo']]),
    gradient('linearGradient', 'wood-shine', { x1: '0', y1: '0', x2: '0', y2: String(hgt), gradientUnits: 'userSpaceOnUse' }, [['0%', 'shine-stop', 0.9], ['42%', 'shine-stop', 0.12], ['100%', 'shine-stop', 0]]),
    gradient('linearGradient', 'lip-grad', { x1: '0', y1: '0', x2: '0', y2: String(hgt), gradientUnits: 'userSpaceOnUse' }, [['0%', 'lip-stop-dark', 0.55], ['55%', 'lip-stop-dark', 0.15], ['100%', 'lip-stop-light', 0.5]]),
  );
  const nap = svgNode('pattern', { id: 'felt-nap', width: String(NAP_TILE), height: String(NAP_TILE), patternUnits: 'userSpaceOnUse' });
  nap.append(svgNode('image', { href: NAP, width: String(NAP_TILE), height: String(NAP_TILE) }));
  defs.append(nap);
  svg.append(
    defs,
    svgNode('path', { d: outer, class: 'rail-shadow' }),
    svgNode('path', { d: outer, class: 'rail-rim', 'stroke-width': String(rail * 1.1 + 2) }),
    svgNode('path', { d: outer, class: 'rail', 'stroke-width': String(rail * 1.1) }),
    ...GRAIN.map(({ at, width, dash, tone }) =>
      svgNode('path', { d: feltPath(cx, cy, a + at * rail, b + at * rail, n), class: `grain grain-${tone}`, 'stroke-width': String(width), 'stroke-dasharray': dash }),
    ),
    svgNode('path', { d: edge, class: 'rail-shine', 'stroke-width': String(Math.max(1, rail * 0.1)) }),
    svgNode('path', { d: lip, class: 'rail-lip', 'stroke-width': '2.2' }),
    svgNode('path', { d: inner, class: 'felt' }),
    svgNode('path', { d: inner, class: 'felt-nap' }),
    svgNode('path', { d: line, class: 'felt-line' }),
  );
  return svg;
}

/**
 * The room's brand for the middle of the felt: mark, name and site, then a
 * tag line: the table's own line (`info`) or the engine credit.
 */
function feltBrand(felt, info) {
  const name = roomName();
  const site = roomSite();
  const credit = name.trim().toUpperCase() === ENGINE_NAME ? roomTagline() : t('table.poweredBy', { name: ENGINE_NAME });
  const tag = info ?? credit;
  return h(
    'div',
    { class: 'felt-brand measuring', 'aria-hidden': 'true', vars: { x: `${felt.cx}px`, y: `${felt.cy}px` } },
    brandMark(),
    h('span', { class: 'fb-name' }, name),
    site ? h('span', { class: 'fb-site' }, site) : null,
    tag ? h('span', { class: `fb-tag${info ? ' fb-info' : ''}` }, tag) : null,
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

/**
 * Scales the brand (its unit --u) to fill the free area without crossing the
 * rail. The table's line keeps a readable size of its own: it takes one line
 * of the area's height and is cut to its width. Where the brand would be too
 * small to read, only the table's line stays.
 */
function fitBrand(el, geo) {
  const area = brandArea(geo);
  const info = el.querySelector('.fb-info');
  if (info) info.hidden = true;
  const w = el.offsetWidth;
  const hh = el.offsetHeight;
  if (info) info.hidden = false;
  if (!w || !hh) return;
  const line = info ? 20 : 0;
  const u = 10 * Math.min(area.w / w, Math.max(0, area.h - line) / hh);
  const tight = u < 2.6;
  el.hidden = tight && !info;
  el.classList.toggle('is-tight', tight);
  vars(el, { u: `${Math.min(15, u).toFixed(2)}px`, 'info-w': `${Math.max(0, Math.floor(area.w))}px` });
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
export const dealerButton = (spot) => h('div', { class: 'dealer', vars: { x: `${spot.button.x}px`, y: `${spot.button.y}px` }, title: t('table.dealer') }, t('table.dealerLetter'));

/** Keeps what is already on the felt: the same card, chip or seat is never rebuilt. */
const sigs = new WeakMap();
const cardKey = (el) => el.dataset.card ?? (el.classList.contains('pcard-back') ? 'back' : 'slot');

/** The showdown lights and dims cards in place: these classes never make a card a new one. */
const MARKS = ['is-win', 'is-dim'];
const plain = (el) => el.className.split(' ').filter((name) => !MARKS.includes(name)).join(' ');
const copyMarks = (from, to) => MARKS.forEach((name) => to.classList.toggle(name, from.classList.contains(name)));

/** The same card (or action tag) as before, so the old node can stay and keep its animation. */
const sameNode = (a, b) => plain(a) === plain(b) && a.dataset.card === b.dataset.card && a.textContent === b.textContent;

/**
 * Makes `layer` hold `items` ({ key, el }) with the fewest DOM changes. A node
 * whose markup is unchanged is kept as is; a changed one is replaced (cards and
 * tags that did not change move over to the new node); a dealer button only
 * has its position updated so it glides. Returns what happened per key.
 */
function reconcile(layer, items, { settled, rounds }) {
  const before = new Map(Array.from(layer.children, (child) => [child.dataset.key, child]));
  const focused = layer.contains(document.activeElement) ? document.activeElement : null;
  const result = { entered: [], updated: [], gone: [], adopted: new Set(), changed: false };
  const next = [];
  for (const { key, el, k } of items) {
    el.dataset.key = key;
    const old = before.get(key);
    before.delete(key);
    const sig = el.outerHTML;
    if (old && sigs.get(old) === sig && !el.querySelector('video') && !(rounds && el.querySelector('.seat-cards'))) {
      next.push(old);
    } else if (old && el.classList.contains('dealer') && settled) {
      old.style.cssText = el.style.cssText;
      old.dataset.slot = el.dataset.slot;
      sigs.set(old, sig);
      next.push(old);
      result.changed = true;
    } else {
      sigs.set(el, sig);
      next.push(el);
      result.changed = true;
      if (old) {
        const had = old.querySelectorAll('.seat-cards .pcard').length;
        // A new hand deals fresh cards, so nothing is carried over then.
        if (!rounds) {
          for (const selector of ['.seat-cards .pcard', '.seat-tag']) {
            const mine = el.querySelectorAll(selector);
            const theirs = old.querySelectorAll(selector);
            mine.forEach((node, i) => {
              if (!theirs[i] || !sameNode(node, theirs[i])) return;
              copyMarks(node, theirs[i]);
              node.replaceWith(theirs[i]);
              result.adopted.add(theirs[i]);
            });
          }
        }
        old.remove();
        result.updated.push({ el, old, k, key, had });
      } else result.entered.push({ el, k, key });
    }
  }
  // Gone nodes first, so kept ones are never moved (moving restarts animations).
  for (const old of before.values()) {
    old.remove();
    result.gone.push(old);
    result.changed = true;
  }
  let cursor = layer.firstChild;
  for (const node of next) {
    if (node === cursor) cursor = cursor.nextSibling;
    else layer.insertBefore(node, cursor);
  }
  if (focused && !focused.isConnected) {
    const replacement = next.find((node) => node.dataset.key === focused.closest('[data-key]')?.dataset.key);
    (replacement?.matches('button') ? replacement : replacement?.querySelector('.seat-plate'))?.focus({ preventScroll: true });
  }
  return result;
}

export function createStage({ scene, label = t('table.label'), corners = 0 }) {
  const feltSvg = h('div', { class: 'felt-layer', 'aria-hidden': 'true' });
  const center = h('div', { class: 'felt-center' });
  const seatsLayer = h('div', { class: 'seats-layer' });
  const chipsLayer = h('div', { class: 'chips-layer', 'aria-hidden': 'true' });
  const el = h('section', { class: 'stage', 'aria-label': label }, feltSvg, center, chipsLayer, seatsLayer);

  // The middle of the felt is built once and patched: brand, then the pot,
  // the five board places and the result, each replaced only when it changes.
  let brandEl = null;
  const potLine = h('div', { class: 'pot-line' });
  const boardEl = h('div', { class: 'board', role: 'group', 'aria-label': t('table.board') });
  const wrap = h('div', { class: 'board-wrap' }, potLine);
  let feltKey = '';
  let brandKey = '';
  let potSig = '';
  let geoKey = '';
  let round = null;
  let painted = false;

  function patchBoard(cards, moving) {
    if (!cards) {
      const had = boardEl.isConnected;
      boardEl.remove();
      return had;
    }
    let changed = !boardEl.isConnected;
    let marked = false;
    if (changed) potLine.after(boardEl);
    cards.forEach((next, i) => {
      const old = boardEl.children[i];
      if (old && cardKey(old) === cardKey(next)) {
        // The same card, lit or dimmed by the showdown: its classes change, the node stays.
        if (MARKS.some((name) => old.classList.contains(name) !== next.classList.contains(name))) {
          copyMarks(next, old);
          marked = true;
        }
        return;
      }
      changed = true;
      if (old) old.replaceWith(next);
      else boardEl.append(next);
      if (next.dataset.card !== undefined) moving.push({ el: next, i });
    });
    while (boardEl.children.length > cards.length) boardEl.lastChild.remove();
    // Before the flop the places hold the board's room but stay unseen; once
    // cards are out, the dashed places say how many are still to come.
    boardEl.classList.toggle('is-pending', !cards.some((c) => c.dataset.card !== undefined));
    boardEl.classList.toggle('is-showdown', cards.some((c) => c.classList.contains('is-win') || c.classList.contains('is-dim')));
    return changed || marked;
  }

  function paint() {
    const w = el.clientWidth;
    const hgt = el.clientHeight;
    const s = scene();
    if (!s || w < 50 || hgt < 50) return;
    const geo = layoutTable(w, hgt, Math.max(2, s.count), { hero: s.hero, corners });
    const { felt, board } = geo;
    const count = Math.min(s.count, geo.seats.length);

    // Motion only for changes between two paints of the same size: the first
    // paint, a resize and a hidden tab just show the table as it is.
    const nextGeoKey = `${w}x${hgt}:${count}:${Boolean(s.hero)}`;
    const settled = painted && nextGeoKey === geoKey && !document.hidden;
    const rounds = settled && s.round !== undefined && s.round !== round;
    let changed = nextGeoKey !== geoKey;
    geoKey = nextGeoKey;
    round = s.round;

    // The wooden rail, a little wider than the seats' rail line needs: 4.4% of the short side, 12 to 26 px.
    const rail = Math.max(12, Math.min(26, Math.min(w, hgt) * 0.044));
    const nextFelt = `${w},${hgt},${felt.cx},${felt.cy},${felt.a},${felt.b},${felt.n},${rail}`;
    if (nextFelt !== feltKey) {
      feltKey = nextFelt;
      render(feltSvg, svgFelt(w, hgt, felt, rail));
    }

    // The skeleton (or anything else) a screen put in the centre is replaced once.
    if (wrap.parentNode !== center) render(center, wrap);
    const brand = feltBrand(felt, s.info ?? null);
    const nextBrand = `${geoKey}|${brand.outerHTML}`;
    if (nextBrand !== brandKey || !brandEl?.isConnected) {
      brandKey = nextBrand;
      brandEl?.remove();
      brandEl = brand;
      center.prepend(brand);
      fitBrand(brand, geo);
      changed = true;
    }
    vars(wrap, { x: `${board.x}px`, y: `${board.y}px`, cw: `${board.cardW}px` });

    const dealt = [];
    if (patchBoard(s.board, dealt)) changed = true;
    const nextPot = s.pot ? s.pot.outerHTML : '';
    const potChanged = nextPot !== potSig;
    if (potChanged) {
      render(potLine, s.pot);
      changed = true;
    }
    const hadPot = Boolean(potSig);
    potSig = nextPot;
    const slots = geo.seats.slice(0, count);
    const seatItems = [];
    const chipItems = [];
    slots.forEach((spot, k) => {
      const seat = s.seat(k, spot);
      if (seat) seatItems.push({ key: `s${k}:${seat.dataset.player ?? 'empty'}`, el: seat, k });
      for (const chip of [s.chips(k, spot)].flat()) {
        if (!chip) continue;
        const dealer = chip.classList.contains('dealer');
        if (dealer) chip.dataset.slot = String(k);
        // A payout is one chip per pot (`data-pay`), so the next pot's chips come out of the pot afresh.
        const kind = dealer ? 'dealer' : `${k}:${chip.classList.contains('bet-won') ? `won${chip.dataset.pay ?? ''}` : 'bet'}`;
        chipItems.push({ key: kind, el: chip, k });
      }
    });
    const seatsDiff = reconcile(seatsLayer, seatItems, { settled, rounds });
    const chipsDiff = reconcile(chipsLayer, chipItems, { settled, rounds });
    changed ||= seatsDiff.changed || chipsDiff.changed;

    vars(el, { sw: `${geo.seatW}px`, cw: `${board.cardW}px` });
    el.classList.toggle('portrait', geo.portrait);
    // Hand names depend on everything above; skip the measuring when nothing moved.
    if (changed) fitSeatHands(el, seatsLayer, chipsLayer, center);
    painted = true;
    if (settled) play({ dealt, seatsDiff, chipsDiff, rounds, potChanged: potChanged && hadPot, count });
  }

  /** Cards, bets and the pot move: runs after the DOM and the hand names are final. */
  function play({ dealt, seatsDiff, chipsDiff, rounds, potChanged, count }) {
    const deals = [];
    const reveals = [];
    let turned = 0;
    for (const { el: node, had = 0 } of [...seatsDiff.entered, ...seatsDiff.updated]) {
      let turning = false;
      node.querySelectorAll('.seat-cards .pcard').forEach((card, i) => {
        // Cards that came over from the old seat are unchanged; the rest are new.
        if (seatsDiff.adopted.has(card)) return;
        if (rounds || !had) deals.push({ card, k: Number(node.dataset.key.match(/^s(\d+)/)[1]), i, hero: node.classList.contains('hero') });
        else if (card.dataset.card !== undefined) {
          // Showdown: each hand that was face down turns over where it lies, one seat after another.
          reveals.push({ card, i, n: turned });
          turning = true;
        }
      });
      if (turning) turned += 1;
    }
    const wrapRect = wrap.getBoundingClientRect();
    const boardMid = { x: wrapRect.left + wrapRect.width / 2, y: wrapRect.top + wrapRect.height / 2 };
    const potAt = { x: boardMid.x, y: wrapRect.top - 14 };

    // Hole cards: one card to each seat clockwise from the button, then the second.
    if (deals.length) {
      const button = chipsLayer.querySelector('.dealer');
      const from = button ? centerOf(button) : boardMid;
      const buttonSlot = Number(button?.dataset.slot ?? -1);
      deals.sort((a, b) => a.i - b.i || ((a.k - buttonSlot - 1 + count) % count) - ((b.k - buttonSlot - 1 + count) % count));
      const gap = Math.min(90, 900 / deals.length);
      deals.forEach(({ card, hero }, n) => {
        fly(card, from, { delay: n * gap, duration: 420, scale: 0.5 });
        // Your own cards turn up once they land; the others stay face down.
        if (hero) flip(card, { delay: n * gap + 360 });
      });
    }
    // Showdown: a hand that was face down turns over where it lies.
    reveals.forEach(({ card, i, n }) => flip(card, { delay: n * 160 + i * 110 }));
    // The flop is three cards in a row; the turn and river are one.
    dealt.sort((a, b) => a.i - b.i).forEach(({ el: card }, n) => {
      fly(card, boardMid, { delay: n * 140, duration: 400, scale: 0.55 });
      flip(card, { delay: n * 140 + 200 });
    });

    // Bets that left the felt go to the pot; chips paid out come from it.
    const ghosts = chipsDiff.gone.filter((node) => node.classList.contains('bet'));
    ghosts.forEach((node, n) => {
      node.dataset.ghost = 'true';
      chipsLayer.append(node);
      sweep(node, node.classList.contains('bet-won') ? null : potAt, { delay: n * 40 });
    });
    const sweepTime = ghosts.some((node) => !node.classList.contains('bet-won')) ? 380 : 0;
    let paid = 0;
    for (const { el: chip, k } of chipsDiff.entered) {
      if (!chip.classList.contains('bet')) continue;
      if (chip.classList.contains('bet-won')) {
        fly(chip, potAt, { delay: sweepTime + paid * 90, duration: 560, scale: 0.5 });
        paid += 1;
      } else {
        const seat = seatsLayer.querySelector(`[data-key^="s${k}:"]`);
        if (seat) fly(chip, centerOf(seat), { duration: 300, scale: 0.7 });
      }
    }
    if (potChanged || sweepTime) {
      const pot = potLine.firstElementChild;
      if (pot) bump(pot, { delay: sweepTime });
    }
  }

  // Size changes arrive in bursts (a keyboard, a rotation, the dock changing
  // height): paint once per frame, not once per notification. The first paint
  // is immediate so the table never appears blank.
  let frame = 0;
  const resize = new ResizeObserver(() => {
    if (!painted) {
      paint();
      return;
    }
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      paint();
    });
  });
  resize.observe(el);
  return {
    el,
    center,
    paint,
    destroy: () => {
      resize.disconnect();
      cancelAnimationFrame(frame);
      frame = 0;
    },
  };
}
