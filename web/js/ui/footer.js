// The site footer: the legal pages and the source code, on the pages people read through.

import { h } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { href } from '../core/router.js';
import { icon } from './icons.js';

export const REPOSITORY = 'https://github.com/NLH-rs/NLH';

export function siteFooter() {
  const github = h('a', { class: 'foot-icon', href: REPOSITORY, target: '_blank', rel: 'noopener noreferrer', 'aria-label': t('legal.github'), 'data-tip': t('legal.github') }, icon('github'));
  return h('footer', { class: 'site-foot' },
    h('nav', { 'aria-label': t('legal.nav') },
      h('a', { href: href('privacy') }, t('legal.privacy')),
      h('a', { href: href('terms') }, t('legal.terms')),
      github));
}
