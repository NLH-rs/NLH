// The icon system: line icons on a 24-unit grid, drawn with `currentColor`,
// stroke 1.8, round caps and joins, no fixed size (CSS sizes `svg.icon`, 20px
// by default, 18px in buttons). Built with DOM APIs (no innerHTML).
//
//   icon(name, label?)       a line icon; decorative unless `label` is given
//   tableIcon(seats, kind?)  a table seen from above with `seats` (2..9) seat dots
//   chains.js                the multi-colour network logos (a separate set)
//
// An icon is a list of path strings (stroked) or `{ d, fill: true }` shapes
// (solid: dots and small marks). Draw new icons the same way: 24 grid, 2 units
// of padding, optical size about 20 x 20, only straight, round-capped strokes.

import { s } from '../core/dom.js';

/** A solid dot, for seats and bullets. */
const dot = (cx, cy, r = 1.5) => ({ d: `M${cx - r} ${cy}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0z`, fill: true });
/** The table of the size icons: a racetrack with seat dots above and below. */
const TABLE = 'M6.35 8h11.3a4 4 0 0 1 0 8H6.35a4 4 0 0 1 0-8z';

const ICONS = {
  leaderboard: ['M3 20h18', 'M5 16v-5h3v5', 'M10.5 16V4h3v12', 'M16 16V8h3v8'],
  // Money
  withdraw: ['M12 15V3.5', 'm7.5 8 4.5-4.5L16.5 8', 'M3.5 15v3.5a2 2 0 0 0 2 2h13a2 2 0 0 0 2-2V15'],
  deposit: ['M12 3.5V15', 'm7.5 10.5 4.5 4.5 4.5-4.5', 'M3.5 15v3.5a2 2 0 0 0 2 2h13a2 2 0 0 0 2-2V15'],
  hash: ['M10 3 6.5 21', 'M17.5 3 14 21', 'M4 9h16.5', 'M3.5 15H20'],
  chip: ['M12 20.5a8.5 8.5 0 1 0 0-17 8.5 8.5 0 0 0 0 17z', 'M12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7z', 'M12 3.5v5', 'M12 15.5v5', 'M3.5 12h5', 'M15.5 12h5'],
  // Actions at the table
  fold: ['M7.5 4.5h8A1.5 1.5 0 0 1 17 6v12a1.5 1.5 0 0 1-1.5 1.5h-8A1.5 1.5 0 0 1 6 18V6a1.5 1.5 0 0 1 1.5-1.5z', 'm9.5 10 5 5', 'm14.5 10-5 5'],
  raise: ['m6 12 6-6 6 6', 'm6 19 6-6 6 6'],
  // Editing and accounts
  trash: ['M4.5 7h15', 'M9.5 7V4.5h5V7', 'M6.5 7l.8 12a1.5 1.5 0 0 0 1.5 1.4h6.4a1.5 1.5 0 0 0 1.5-1.4L17.5 7', 'M10 11v6', 'M14 11v6'],
  edit: ['M4 20l1-4L16.5 4.5a2.1 2.1 0 0 1 3 3L8 19z', 'm14.5 6.5 3 3'],
  note: ['M5 4h14v11l-5 5H5z', 'M14 20v-5h5', 'M8.5 9h7', 'M8.5 12.5h4'],
  refresh: ['M20 11a8 8 0 0 0-14.3-4', 'M5 3.5v4h4', 'M4 13a8 8 0 0 0 14.3 4', 'M19 20.5v-4h-4'],
  login: ['M14 4h4a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-4', 'M10 8l4 4-4 4', 'M14 12H4'],
  user_plus: ['M10 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z', 'M3.5 20.5V19a6.5 6.5 0 0 1 11.5-4.2', 'M18.5 14v6', 'M15.5 17h6'],
  ticket: ['M3.5 8.5A1.5 1.5 0 0 1 5 7h14a1.5 1.5 0 0 1 1.5 1.5v2a2 2 0 0 0 0 4v2A1.5 1.5 0 0 1 19 18H5a1.5 1.5 0 0 1-1.5-1.5v-2a2 2 0 0 0 0-4z', 'M14.5 7v2', 'M14.5 11v2', 'M14.5 15v2'],
  palette: ['M12 3.5a8.5 8.5 0 1 0 0 17c1.4 0 2-.9 2-1.8 0-1.2-1-1.6-1-2.7 0-.9.7-1.5 1.7-1.5H17a3.5 3.5 0 0 0 3.5-3.5C20.5 6.7 16.8 3.5 12 3.5z', 'M7.5 11.5h.01', 'M10 7.5h.01', 'M14.5 7.5h.01'],
  link: ['M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1', 'M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1'],
  send: ['M20.5 3.5 3.5 10.8l6.2 2.4 2.4 6.2z', 'M20.5 3.5 9.7 13.2'],
  lock: ['M6 10.5h12a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1v-8a1 1 0 0 1 1-1z', 'M8 10.5V8a4 4 0 0 1 8 0v2.5'],
  help: ['M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z', 'M9.5 9.5a2.5 2.5 0 1 1 3.5 2.3c-.7.4-1 .9-1 1.7', 'M12 17h.01'],
  warning: ['M12 4 3 19.5h18z', 'M12 10v4.5', 'M12 17.5h.01'],
  speed: ['M4.5 17a8.5 8.5 0 1 1 15 0', 'M12 14l4-4'],
  arrow_left: ['M19 12H5', 'm11 6-6 6 6 6'],
  arrow_right: ['M5 12h14', 'm13 6 6 6-6 6'],
  chevron_up: ['m6 15 6-6 6 6'],
  // Table sizes (the lobby's size filter): a table seen from above
  size_hu: [TABLE, dot(12, 3.5), dot(12, 20.5)],
  size_36: [TABLE, dot(6, 3.5), dot(12, 3.5), dot(18, 3.5), dot(6, 20.5), dot(12, 20.5), dot(18, 20.5)],
  size_full: [TABLE, dot(4.5, 3.5), dot(9.5, 3.5), dot(14.5, 3.5), dot(19.5, 3.5), dot(4.5, 20.5), dot(9.5, 20.5), dot(14.5, 20.5), dot(19.5, 20.5)],
  size_any: [TABLE, dot(6, 3.5), dot(18, 3.5), dot(6, 20.5), dot(18, 20.5), { d: 'M12 12c-2-3.5-5-2.5-5 0s3 3.5 5 0 5-2.5 5 0-3 3.5-5 0z', w: 1.4 }],
  cash: ['M12 3.5c4.4 0 8 1.2 8 2.8S16.4 9 12 9 4 7.9 4 6.3s3.6-2.8 8-2.8z', 'M4 6.3v4c0 1.6 3.6 2.8 8 2.8s8-1.2 8-2.8v-4', 'M4 10.3v4c0 1.6 3.6 2.8 8 2.8s8-1.2 8-2.8v-4', 'M4 14.3v3.4c0 1.6 3.6 2.8 8 2.8s8-1.2 8-2.8v-3.4'],
  trophy: ['M7 3.5h10v5.5a5 5 0 0 1-10 0z', 'M7 5.5H3.5v1.5A4.5 4.5 0 0 0 8 11.5', 'M17 5.5h3.5V7A4.5 4.5 0 0 1 16 11.5', 'M12 14v5.5', 'M7.5 20.5h9'],
  cashier: ['M3 8.5 12 3.5l9 5z', 'M6 11.5v6', 'M12 11.5v6', 'M18 11.5v6', 'M3.5 20.5h17'],
  profile: ['M12 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z', 'M4.5 20.5v-1.5a7.5 7.5 0 0 1 15 0v1.5z'],
  github: ['M9 19c-5 1.5-5-2.5-7-3m14 6v-3.87a3.37 3.37 0 0 0-.94-2.61c3.14-.35 6.44-1.54 6.44-7A5.44 5.44 0 0 0 20 4.77 5.07 5.07 0 0 0 19.91 1S18.73.65 16 2.48a13.38 13.38 0 0 0-7 0C6.27.65 5.09 1 5.09 1A5.07 5.07 0 0 0 5 4.77a5.44 5.44 0 0 0-1.5 3.78c0 5.42 3.3 6.61 6.44 7A3.37 3.37 0 0 0 9 18.13V22'],
  search: ['M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14z', 'm20 20-4-4'],
  grid: ['M4 4h6.5v6.5H4z', 'M13.5 4H20v6.5h-6.5z', 'M4 13.5h6.5V20H4z', 'M13.5 13.5H20V20h-6.5z'],
  filter: ['M4 8h7', 'M17 8h3', 'M4 16h3', 'M13 16h7', 'M14 5.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5z', 'M10 13.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5z'],
  close: ['M6 6l12 12', 'M18 6 6 18'],
  back: ['M15 5l-7 7 7 7'],
  chevron: ['m9 5 7 7-7 7'],
  down: ['m6 9 6 6 6-6'],
  plus: ['M12 5v14', 'M5 12h14'],
  minus: ['M5 12h14'],
  more: ['M5 12h.01', 'M12 12h.01', 'M19 12h.01'],
  leave: ['M14 4h4a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-4', 'M10 16l-4-4 4-4', 'M6 12h10'],
  topup: ['M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z', 'M12 8v8', 'M8 12h8'],
  sun: ['M12 16a4 4 0 1 0 0-8 4 4 0 0 0 0 8z', 'M12 2.5v2', 'M12 19.5v2', 'M4.6 4.6 6 6', 'M18 18l1.4 1.4', 'M2.5 12h2', 'M19.5 12h2', 'M4.6 19.4 6 18', 'M18 6l1.4-1.4'],
  moon: ['M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z'],
  monitor: ['M4 5h16v11H4z', 'M9 20h6', 'M12 16v4'],
  copy: ['M9 9h10v11H9z', 'M5 15V4h10'],
  check: ['m5 12.5 4.5 4.5L19 7.5'],
  external: ['M14 4h6v6', 'M20 4l-9 9', 'M18 14v5H5V6h5'],
  sound: ['M4 10h4l5-4v12l-5-4H4z', 'M16.5 9a4 4 0 0 1 0 6', 'M19 6.5a7.5 7.5 0 0 1 0 11'],
  mute: ['M4 10h4l5-4v12l-5-4H4z', 'm17 10 4 4', 'm21 10-4 4'],
  vibrate: ['M8 4h8v16H8z', 'M4 8v8', 'M20 8v8'],
  shield: ['M12 3 5 6v5c0 4.5 3 8.3 7 10 4-1.7 7-5.5 7-10V6z', 'm9 12 2 2 4-4'],
  users: ['M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7z', 'M3 19c.6-3 3-4.8 6-4.8s5.4 1.8 6 4.8', 'M16 4.5a3.5 3.5 0 0 1 0 6.5', 'M18 14.5c1.6.6 2.7 2.2 3 4.5'],
  clock: ['M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z', 'M12 7v5l3 2'],
  layers: ['m12 3 9 5-9 5-9-5z', 'm3 13 9 5 9-5'],
  down_arrow: ['M12 4v15', 'm6 13 6 6 6-6'],
  up_arrow: ['M12 20V5', 'm6 11 6-6 6 6'],
  history: ['M4 13a8.5 8.5 0 1 0 2.2-5.7', 'M3.5 4v4.5H8', 'M12.5 8v4.5l3 1.8'],
  key: ['M8 15a4 4 0 1 0 0-8 4 4 0 0 0 0 8z', 'M11.5 11H21', 'M18 11v3', 'M15 11v2'],
  logout: ['M10 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h4', 'M14 8l4 4-4 4', 'M18 12H9'],
  eye: ['M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z', 'M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z'],
  bolt: ['M13 3 5 13.5h6L10 21l8-10.5h-6z'],
  info: ['M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z', 'M12 11v6', 'M12 7.5h.01'],
  qr: ['M4 4h6v6H4z', 'M14 4h6v6h-6z', 'M4 14h6v6H4z', 'M14 14h2v2h-2z', 'M18 18h2v2h-2z', 'M18 14h2', 'M14 20h2'],
  seat: ['M7 4h10v8H7z', 'M5 12h14v3H5z', 'M7 15v5', 'M17 15v5'],
  felt: ['M3 12c0-4 4-7 9-7s9 3 9 7-4 7-9 7-9-3-9-7z', 'M7 12c0-2 2.2-3.5 5-3.5s5 1.5 5 3.5-2.2 3.5-5 3.5-5-1.5-5-3.5z'],
  cards: ['M5 6.5 12 4l3 9-7 2.5z', 'M12.5 7.5 18 6l2.5 9.5-7 2'],
  spark: ['M12 3v4', 'M12 17v4', 'M3 12h4', 'M17 12h4', 'm5.6 5.6 2.8 2.8', 'm15.6 15.6 2.8 2.8', 'm5.6 18.4 2.8-2.8', 'm15.6 8.4 2.8-2.8'],
  play: ['M8 4.5v15l12-7.5z'],
  pause: ['M8 5v14', 'M16 5v14'],
  first: ['M6 5v14', 'M18 5l-9 7 9 7z'],
  last: ['M18 5v14', 'M6 5l9 7-9 7z'],
  share: ['M12 15V4', 'm8 8 4-4 4 4', 'M5 13v6h14v-6'],
  list: ['M9 6h11', 'M9 12h11', 'M9 18h11', 'M4.5 6h.01', 'M4.5 12h.01', 'M4.5 18h.01'],
  mic: ['M12 3a3 3 0 0 0-3 3v6a3 3 0 0 0 6 0V6a3 3 0 0 0-3-3z', 'M5.5 11a6.5 6.5 0 0 0 13 0', 'M12 17.5V21'],
  mic_off: ['M3 3l18 18', 'M9 9v3a3 3 0 0 0 4.9 2.3', 'M15 10.5V6a3 3 0 0 0-5.8-1.1', 'M5.5 11a6.5 6.5 0 0 0 10.6 5', 'M18.4 13a6.4 6.4 0 0 0 .1-2', 'M12 17.5V21'],
  cam: ['M3.5 7h11v10h-11z', 'm14.5 10.5 6-3.5v10l-6-3.5'],
  cam_off: ['M3 3l18 18', 'M8.5 7h6v6', 'M14.5 17h-11V7', 'm14.5 10.5 6-3.5v10l-3.5-2'],
  headphones: ['M4 14v-2a8 8 0 0 1 16 0v2', 'M4 14h3v6H5a1 1 0 0 1-1-1z', 'M20 14h-3v6h2a1 1 0 0 0 1-1z'],
  agent: ['M7 8h10v9H7z', 'M12 4v4', 'M10 12h.01', 'M14 12h.01', 'M10 15h4', 'M4 11v3', 'M20 11v3'],
  wifi_off: ['M3 3l18 18', 'M8.5 16.5a5 5 0 0 1 7 0', 'M5 12.5a10 10 0 0 1 5-2.6', 'M14 9.9a10 10 0 0 1 5 2.6', 'M12 20h.01'],
};

/**
 * Icons that point somewhere or mean "forward": they are mirrored in right-to-left
 * languages (`.i-flip`, css/base.css). Symmetric ones (close, plus, more) and
 * pictures (a key, a cup, a clock) never are.
 */
const FLIPS = new Set(['back', 'arrow_left', 'arrow_right', 'chevron', 'first', 'last', 'play', 'login', 'logout', 'send']);

/** An inline SVG icon that is decorative unless `label` is given. */
export function icon(name, label) {
  const shapes = ICONS[name] ?? ICONS.info;
  return s(
    'svg',
    {
      class: `icon i-${name}${FLIPS.has(name) ? ' i-flip' : ''}`,
      viewBox: '0 0 24 24',
      fill: 'none',
      stroke: 'currentColor',
      'stroke-width': '1.8',
      'stroke-linecap': 'round',
      'stroke-linejoin': 'round',
      'aria-hidden': label ? null : 'true',
      role: label ? 'img' : null,
      'aria-label': label ?? null,
    },
    shapes.map((shape) => {
      if (typeof shape === 'string') return s('path', { d: shape });
      if (shape.fill) return s('path', { d: shape.d, fill: 'currentColor', stroke: 'none' });
      return s('path', { d: shape.d, 'stroke-width': shape.w });
    }),
  );
}

// The owner's names for the drawn UI icons.
Object.assign(ICONS, { account: ICONS.profile, tournaments: ICONS.trophy, cash_games: ICONS.cash });

/** Whether `name` is in the line-icon set. */
export const hasIcon = (name) => name in ICONS;

// Seat dots of a table seen from above (x, y on a 100 x 60 board), by seat count.
const TABLE_SEATS = {
  2: [[50, 6], [50, 54]],
  3: [[32, 6], [68, 6], [50, 54]],
  4: [[32, 6], [68, 6], [32, 54], [68, 54]],
  5: [[23, 6], [50, 6], [77, 6], [32, 54], [68, 54]],
  6: [[23, 6], [50, 6], [77, 6], [23, 54], [50, 54], [77, 54]],
  7: [[23, 6], [50, 6], [77, 6], [32, 54], [68, 54], [5, 30], [95, 30]],
  8: [[23, 6], [50, 6], [77, 6], [23, 54], [50, 54], [77, 54], [5, 30], [95, 30]],
  9: [[25, 6], [50, 6], [75, 6], [35, 54], [65, 54], [6, 20], [6, 40], [94, 20], [94, 40]],
};

/**
 * A table with `seats` (2..9) seat dots, for the lobby's tiles and filters.
 * `kind`: 'outline' (default), 'soft' (tinted) or 'felt' (green). Sized by CSS
 * like any icon (`svg.table-icon`, 5:3), and takes the text colour.
 */
export function tableIcon(seats, kind = 'outline', label) {
  const spots = TABLE_SEATS[Math.min(9, Math.max(2, Math.round(seats)))];
  return s(
    'svg',
    { class: `icon table-icon is-${kind}`, viewBox: '0 0 100 60', 'aria-hidden': label ? null : 'true', role: label ? 'img' : null, 'aria-label': label ?? null },
    s('rect', { x: '15', y: '15', width: '70', height: '30', rx: '15', class: 'ti-felt', 'stroke-width': '2.8' }),
    spots.map(([cx, cy]) => s('circle', { cx, cy, r: '3.5', fill: 'currentColor' })),
  );
}
