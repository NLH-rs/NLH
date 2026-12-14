import { h } from '../core/dom.js';
import { room, roomLogo } from '../core/room.js';

export const ENGINE_NAME = 'NLH';
export const roomName = () => room.name;
export const roomTagline = () => room.tagline;
const mark = new URL('../../favicon.svg', import.meta.url).href;

export function brandMark({ label = '', className = 'brand-mark' } = {}) {
  return h('img', { class: `${className} brand-logo`, src: roomLogo() ?? mark, alt: label, draggable: 'false' });
}
