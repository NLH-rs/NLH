// Privacy policy and terms of service: plain sections from the language files.

import { h, render } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { siteFooter } from '../ui/footer.js';
import { roomName } from '../ui/brand.js';

const SECTIONS = { privacy: 7, terms: 7 };
// The date of the latest wording; change it with the text.
const UPDATED = Date.UTC(2026, 11, 17);

export function mountLegal(host, { name }) {
  const date = new Intl.DateTimeFormat(document.documentElement.lang || undefined, { dateStyle: 'long', timeZone: 'UTC' }).format(UPDATED);
  render(host, h('div', { class: 'page legal' },
    h('article', { class: 'card legal-doc' },
      h('h1', null, t(`title.${name}`)),
      h('p', { class: 'legal-updated' }, t('legal.updated', { date })),
      Array.from({ length: SECTIONS[name] }, (_, i) => h('section', null,
        h('h2', null, t(`legal.${name}.s${i + 1}.title`)),
        h('p', null, t(`legal.${name}.s${i + 1}.body`, { room: roomName() }))))),
    siteFooter()));
}
