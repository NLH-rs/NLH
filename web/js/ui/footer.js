// The site footer: the legal pages and the source code, on the pages people read through.

import { h } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { href } from '../core/router.js';
import { icon } from './icons.js';

export const REPOSITORY = 'https://github.com/NLH-rs/NLH';

/** An icon link: its name is the tooltip and the accessible label. */
const iconLink = (name, label, attrs) => h('a', { class: 'foot-icon', 'aria-label': label, 'data-tip': label, ...attrs }, icon(name));

export function siteFooter() {
  // The legal pages sit at the start, the source code at the end.
  return h('footer', { class: 'site-foot' },
    h('nav', { 'aria-label': t('legal.nav') },
      h('div', { class: 'foot-legal' },
        iconLink('shield', t('legal.privacy'), { href: href('privacy') }),
        iconLink('note', t('legal.terms'), { href: href('terms') })),
      iconLink('github', t('legal.github'), { href: REPOSITORY, target: '_blank', rel: 'noopener noreferrer' })));
}
