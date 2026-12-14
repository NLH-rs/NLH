import { h, render } from '../core/dom.js';
import { LOCALES, locale, setLocale, t } from '../core/i18n.js';
import { setPref } from '../core/prefs.js';
import { roomLogo } from '../core/room.js';
import { session } from '../core/session.js';
import { account } from '../core/store.js';
import { avatar, toast } from './components.js';
import { brandMark, roomName } from './brand.js';
import { icon } from './icons.js';

function languageMenu() {
  const select = h('select', {
    'aria-label': t('pref.language'),
    async onchange() {
      const code = select.value;
      if (await setLocale(code) !== code && select.isConnected) {
        select.value = locale();
        toast(t('pref.languageFailed'), { kind: 'error' });
      }
    },
  }, LOCALES.map(({ code, name, dir }) => h('option', { value: code, lang: code, dir }, name)));
  select.value = locale();
  return h('label', { class: 'locale-control', title: t('pref.language') },
    h('span', { 'aria-hidden': 'true' }, locale().split('-')[0].toUpperCase()), icon('chevron'), select);
}

export function paintDock(dock, route) {
  const active = route.section ?? (route.name === 'tournament' ? 'tournaments' : route.name);
  const games = account.value?.me?.games;
  const badges = {
    cash: games?.tables?.length,
    tournaments: games?.tournaments?.length,
    cashier: account.value?.withdrawals?.filter(w => ['pending', 'signed', 'broadcast'].includes(w.status)).length,
  };
  const key = JSON.stringify([active, badges, roomName(), roomLogo(), session.id, session.name, locale()]);
  if (key === dock.dataset.key) return;
  dock.dataset.key = key;
  const focus = [...dock.querySelectorAll('a,button,select')].indexOf(document.activeElement);
  function link(name, glyph) {
    const profile = name === 'profile';
    const label = t(`nav.${profile && !session.signedIn ? 'join' : name}`);
    return h('a', {
      class: `tab tab-${name}`, href: `/${name}`, title: label,
      'aria-current': active === name ? 'page' : null,
    }, profile && session.signedIn ? avatar(session.name, session.id, 'nav-avatar') : icon(glyph),
    h('span', null, label),
    badges[name] ? h('b', { 'aria-label': t('nav.active', { count: badges[name] }) }, badges[name]) : null);
  }
  render(dock, h('div', { class: 'masthead' },
    h('a', { class: 'wordmark', href: '/', 'aria-label': t('nav.lobby', { room: roomName() }) },
      brandMark(), h('strong', null, roomName())),
    h('div', { class: 'sections' }, link('cash', 'cash'), link('tournaments', 'trophy'), link('cashier', 'cashier')),
    h('div', { class: 'utilities' }, languageMenu(),
      h('button', {
        class: 'theme-control', type: 'button', title: t('pref.theme'),
        onclick: () => setPref('theme', document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark'),
      }, h('span', null, icon('moon'), h('span', { class: 'sr-only' }, t('pref.theme.dark'))),
      h('span', null, icon('sun'), h('span', { class: 'sr-only' }, t('pref.theme.light'))))),
    link('profile', 'profile')));
  if (focus >= 0) dock.querySelectorAll('a,button,select')[focus]?.focus({ preventScroll: true });
}
