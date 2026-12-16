// Table geometry. The felt is a superellipse (a rounded racetrack) that fills
// the stage. Seat slots follow its rail clockwise from the bottom centre.
// Seat bounds leave room for the viewer's cards even when they are watching,
// so sitting down does not move the felt or the board.

const SAMPLES = 480;

/** Seat boxes (and so camera tiles) are 4:3, height over width. */
export const SEAT_RATIO = 0.75;

function superellipse(cx, cy, a, b, n) {
  const pts = [];
  for (let i = 0; i <= SAMPLES; i += 1) {
    // Start at the bottom centre (t = pi/2, y grows downwards) and walk
    // towards the left: clockwise on screen.
    const t = Math.PI / 2 + (i / SAMPLES) * Math.PI * 2;
    const c = Math.cos(t);
    const s = Math.sin(t);
    pts.push({
      x: cx + a * Math.sign(c) * Math.abs(c) ** (2 / n),
      y: cy + b * Math.sign(s) * Math.abs(s) ** (2 / n),
    });
  }
  const cum = [0];
  for (let i = 1; i < pts.length; i += 1) cum.push(cum[i - 1] + Math.hypot(pts[i].x - pts[i - 1].x, pts[i].y - pts[i - 1].y));
  return { pts, cum, length: cum[cum.length - 1] };
}

function pointAt(path, distance) {
  const d = ((distance % path.length) + path.length) % path.length;
  let lo = 0;
  let hi = path.cum.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (path.cum[mid] < d) lo = mid + 1;
    else hi = mid;
  }
  const i = Math.max(1, lo);
  const span = path.cum[i] - path.cum[i - 1] || 1;
  const f = (d - path.cum[i - 1]) / span;
  return { x: path.pts[i - 1].x + (path.pts[i].x - path.pts[i - 1].x) * f, y: path.pts[i - 1].y + (path.pts[i].y - path.pts[i - 1].y) * f };
}

/** SVG path data of the superellipse. */
export function feltPath(cx, cy, a, b, n, steps = 96) {
  const out = [];
  for (let i = 0; i < steps; i += 1) {
    const t = (i / steps) * Math.PI * 2;
    const c = Math.cos(t);
    const s = Math.sin(t);
    const x = cx + a * Math.sign(c) * Math.abs(c) ** (2 / n);
    const y = cy + b * Math.sign(s) * Math.abs(s) ** (2 / n);
    out.push(`${i === 0 ? 'M' : 'L'}${x.toFixed(1)} ${y.toFixed(1)}`);
  }
  return `${out.join('')}Z`;
}

const overlaps = (p, q, gap) =>
  Math.abs(p.x - q.x) * 2 < p.w + q.w + gap * 2 && Math.abs(p.y - q.y) * 2 < p.h + q.h + gap * 2;

const boundsOf = ({ x, y, w, h }) => ({ left: x - w / 2, right: x + w / 2, top: y - h / 2, bottom: y + h / 2 });

/**
 * The camera tile of a seat: the whole reserved box for other players, so it
 * can overlap nothing the layout kept clear (seats, board, corner controls)
 * and every tile has the same 4:3 shape and scales with the seat. `strip` is
 * the height at its bottom edge taken by the name and stack. The viewer's own
 * camera lives in the avatar of their plate, inside their (larger) box.
 */
export function seatTile(seat) {
  const strip = Math.max(20, Math.min(24, seat.h * 0.3));
  return { x: seat.x, y: seat.y, w: seat.w, h: seat.h, strip };
}

/** Keep clockwise order while bringing the viewer (if present) to screen slot zero. */
export function seatOrder(seats, isHero) {
  const start = seats.findIndex(isHero);
  return { order: start > 0 ? [...seats.slice(start), ...seats.slice(0, start)] : seats, hero: start >= 0 };
}

/** Place a box as close as possible to its preferred top left, without covering the blockers. */
export function placeHandLabel(label, bounds, blockers, gap = 3) {
  const minX = bounds.left + gap;
  const maxX = bounds.right - label.width - gap;
  const minY = bounds.top + gap;
  const maxY = bounds.bottom - label.height - gap;
  if (maxX < minX || maxY < minY) return null;

  // In top-left coordinates each obstacle excludes a rectangle enlarged by
  // the label's size. A closest free point is either at the preferred
  // coordinate (clamped to the stage) or on one of these rectangles' edges.
  const blocked = blockers.map((r) => ({
    left: r.left - label.width - gap, right: r.right + gap,
    top: r.top - label.height - gap, bottom: r.bottom + gap,
  }));
  const x = Math.max(minX, Math.min(maxX, label.left));
  const y = Math.max(minY, Math.min(maxY, label.top));
  const xs = [x, minX, maxX, ...blocked.flatMap((r) => [r.left, r.right])];
  const ys = [y, minY, maxY, ...blocked.flatMap((r) => [r.top, r.bottom])];
  let best = null;
  let distance = Infinity;
  for (const yy of ys) {
    if (yy < minY || yy > maxY) continue;
    const row = blocked.filter((r) => yy > r.top && yy < r.bottom);
    for (const xx of xs) {
      if (xx < minX || xx > maxX) continue;
      const d = (xx - label.left) ** 2 + (yy - label.top) ** 2;
      if (d >= distance || row.some((r) => xx > r.left && xx < r.right)) continue;
      if (d === 0) return { x: xx, y: yy };
      best = { x: xx, y: yy };
      distance = d;
    }
  }
  return best;
}

/**
 * Layout for `count` seats in a `width` x `height` stage. Returns the felt
 * (centre, radii, exponent), reserved seat bounds, rendered seat boxes with
 * bet and dealer-button anchors, and the board's card width and centre.
 * Index 0 is the bottom seat. `corners` is the side of a square kept free of
 * seats in each top corner (controls float there): the felt's top edge comes
 * down only as far as the seats near the corners need, before seats shrink.
 */
export function layoutTable(width, height, count, { hero = true, corners = 0 } = {}) {
  const portrait = height > width * 1.05;
  const n = portrait ? 3.4 : 3.8;
  const cx = width / 2;
  const gap = 4;
  let seatW = Math.max(60, Math.min(118, Math.min(width, height) * (portrait ? (count > 6 ? 0.205 : 0.24) : 0.2)));
  const reserved = corners > 0 ? [{ x: corners / 2, y: corners / 2, w: corners, h: corners }, { x: width - corners / 2, y: corners / 2, w: corners, h: corners }] : [];
  let lift = 0;
  let result = null;
  for (let round = 0; round < 64; round += 1) {
    const seatH = seatW * SEAT_RATIO;
    const heroW = seatW * 1.3;
    const heroH = seatH * 1.75;
    // Keep the seat bounds inside the stage with their centres on the rail.
    const a = width / 2 - heroW / 2 - 2;
    const top = seatH / 2 + 2 + lift;
    const bottom = heroH / 2 + 2;
    const b = (height - top - bottom) / 2;
    const ccy = top + b;
    const path = superellipse(cx, ccy, a, b, n);
    const seatBounds = [];
    for (let k = 0; k < count; k += 1) {
      const p = pointAt(path, (k * path.length) / count);
      seatBounds.push({ x: p.x, y: p.y, w: k === 0 ? heroW : seatW, h: k === 0 ? heroH : seatH });
    }
    let clash = false;
    for (let i = 0; i < seatBounds.length && !clash; i += 1) {
      for (let j = i + 1; j < seatBounds.length; j += 1) {
        if (overlaps(seatBounds[i], seatBounds[j], gap)) {
          clash = true;
          break;
        }
      }
    }
    result = { width, height, portrait, felt: { cx, cy: ccy, a, b, n }, seatW, seatH, seatBounds };
    // A seat under a corner control: bring the top of the rail down a little
    // (up to a corner's height), then shrink the seats like any other clash.
    const covered = seatBounds.some((seat, k) => k > 0 && reserved.some((box) => overlaps(seat, box, 0)));
    if (covered && lift < corners) {
      lift += 4;
      continue;
    }
    if (!(clash || covered) || seatW <= 46) break;
    seatW *= 0.94;
  }
  const { felt, seatBounds, seatH } = result;
  result.board = placeBoard(result);
  // Observers still see a regular bottom seat aligned to the bottom edge.
  const seats = seatBounds.map((box, k) =>
    k === 0 && !hero ? { x: box.x, y: height - seatH / 2 - 2, w: seatW, h: seatH, hero: false } : { ...box, hero: k === 0 });
  result.seats = seats;
  const b = result.board;
  const boardBox = { left: b.x - b.width / 2 - 4, right: b.x + b.width / 2 + 4, top: b.y - b.height / 2 - 26, bottom: b.y + b.height / 2 + 4 };
  for (const seat of seats) {
    const dx = felt.cx - seat.x;
    const dy = felt.cy - seat.y;
    const dist = Math.hypot(dx, dy) || 1;
    const ux = dx / dist;
    const uy = dy / dist;
    // Out of the seat box, towards the centre, but never onto the board.
    const edge = Math.min(Math.abs(ux) > 1e-6 ? seat.w / 2 / Math.abs(ux) : Infinity, Math.abs(uy) > 1e-6 ? seat.h / 2 / Math.abs(uy) : Infinity);
    let reach = Math.min(dist * 0.62, edge + 22);
    const hits = (r) => {
      const x = seat.x + ux * r;
      const y = seat.y + uy * r;
      return x + 24 > boardBox.left && x - 24 < boardBox.right && y + 11 > boardBox.top && y - 11 < boardBox.bottom;
    };
    while (reach > edge && hits(reach)) reach -= 2;
    seat.bet = { x: seat.x + ux * reach, y: seat.y + uy * reach };
    seat.button = { x: seat.x + ux * reach * 0.78 - uy * seat.w * 0.4, y: seat.y + uy * reach * 0.78 + ux * seat.w * 0.4 };
  }
  if (seats[0].hero) {
    // The normal dealer anchor can land under the hero's full card faces.
    // Nudge it just far enough to clear the seat, board and a compact wager.
    const seat = seats[0];
    const d = 22;
    const button = placeHandLabel(
      { ...boundsOf({ ...seat.button, w: d, h: d }), width: d, height: d },
      { left: 0, right: width, top: 0, bottom: height },
      [...seats.map(boundsOf), ...reserved.map(boundsOf), boardBox, boundsOf({ ...seat.bet, w: 80, h: 26 })],
    );
    if (button) seat.button = { x: button.x + d / 2, y: button.y + d / 2 };
  }
  return result;
}

// The widest card size whose board (five cards, the pot above them) fits
// between the seats around the felt's centre.
function placeBoard({ felt, seatBounds, seatW }) {
  const innerW = felt.a * 2 * 0.86;
  const innerH = felt.b * 2;
  const blockers = seatBounds.map((s) => ({ left: s.x - s.w / 2 - 6, right: s.x + s.w / 2 + 6, top: s.y - s.h / 2 - 6, bottom: s.y + s.h / 2 + 6 }));
  const startW = Math.min(64, innerW / 5.6, innerH / 3.2);
  for (let cw = startW; cw >= 20; cw -= 1) {
    const boardW = cw * 5 + cw * 0.12 * 4;
    const boardH = cw * 1.4;
    for (const shift of [0, -0.06, 0.06, -0.12, 0.12, -0.18]) {
      const y = felt.cy + shift * felt.b * 2 - boardH * 0.1;
      const box = { left: felt.cx - boardW / 2, right: felt.cx + boardW / 2, top: y - boardH / 2 - 26, bottom: y + boardH / 2 };
      if (box.top < felt.cy - felt.b + 6 || box.bottom > felt.cy + felt.b - 6) continue;
      const hit = blockers.some((r) => r.right > box.left && r.left < box.right && r.bottom > box.top && r.top < box.bottom);
      if (!hit) return { cardW: cw, x: felt.cx, y, width: boardW, height: boardH };
    }
  }
  const cw = Math.max(18, Math.min(seatW * 0.34, innerW / 6));
  return { cardW: cw, x: felt.cx, y: felt.cy, width: cw * 5.5, height: cw * 1.4 };
}
