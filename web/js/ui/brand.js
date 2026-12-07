// The room's mark: an art-deco octagon around a spade, drawn in SVG so it
// scales from a 16 px favicon to the centre of the felt.

import { s } from '../core/dom.js';

export const ROOM_NAME = 'NLH';
export const ROOM_TAGLINE = 'No-Limit Hold’em';

const SPADE = 'M32 13c-6.5 7.6-14 12-14 19.3 0 4.6 3.6 7.7 7.6 7.7 2.4 0 4.5-1 5.6-2.4-.5 4.5-2.2 7.6-4.6 9.4h10.8c-2.4-1.8-4.1-4.9-4.6-9.4 1.1 1.4 3.2 2.4 5.6 2.4 4 0 7.6-3.1 7.6-7.7C46 25 38.5 20.6 32 13z';
const OCTAGON = 'M22 4h20l18 18v20L42 60H22L4 42V22z';

/** The mark alone (decorative unless `label`). */
export function brandMark({ label = null, className = 'brand-mark' } = {}) {
  return s(
    'svg',
    { class: className, viewBox: '0 0 64 64', role: label ? 'img' : null, 'aria-label': label, 'aria-hidden': label ? null : 'true' },
    s('path', { class: 'bm-frame', d: OCTAGON }),
    s('path', { class: 'bm-inner', d: 'M24.5 9h15l15.5 15.5v15L39.5 55h-15L9 39.5v-15z' }),
    s('path', { class: 'bm-spade', d: SPADE }),
  );
}
