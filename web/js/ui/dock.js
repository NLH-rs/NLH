import { h, render } from '../core/dom.js';
import { locale, t } from '../core/i18n.js';
import { playMoney } from '../core/mode.js';
import { setPref } from '../core/prefs.js';
import { roomLogo } from '../core/room.js';
import { session } from '../core/session.js';
import { account } from '../core/store.js';
import { avatar } from './components.js';
import { languagePicker } from './language.js';
import { brandMark, roomName } from './brand.js';
import { icon } from './icons.js';

function languageMenu() {
  const picker = languagePicker();
  const menu = h('div', { id: 'languages', popover: 'auto', class: 'language-menu',
    ontoggle: () => {
      if (menu.matches(':popover-open')) picker.querySelector('[aria-checked="true"]').focus();
    },
  }, picker);
  picker.addEventListener('click', event => {
    if (event.target.closest('button')) menu.hidePopover();
  });
  return [h('button', { type: 'button', class: 'locale-control', popovertarget: menu.id,
    'aria-label': t('pref.language'), title: t('pref.language') },
    locale().split('-')[0].toUpperCase(), icon('chevron')), menu];
}

export function paintDock(dock, route) {
  const active = route.section ?? (route.name === 'tournament' ? 'tournaments' : route.name);
  const games = account.value?.me?.games;
  const badges = {
    cash: games?.tables?.length,
    tournaments: games?.tournaments?.length,
    cashier: account.value?.withdrawals?.filter(w => ['pending', 'signed', 'broadcast'].includes(w.status)).length,
  };
  const key = JSON.stringify([active, badges, roomName(), roomLogo(), session.id, session.name, locale(), playMoney()]);
  if (key === dock.dataset.key) return;
  dock.dataset.key = key;
  const focus = [...dock.querySelectorAll('a,button')].indexOf(document.activeElement);
  function link(name, glyph) {
    const profile = name === 'profile';
    const label = name === 'benchmarks' ? t('benchmark.title') : t(`nav.${profile && !session.signedIn ? 'join' : name}`);
    return h('a', {
      class: `tab tab-${name}`, href: `/${name}`, title: label,
      'aria-current': active === name ? 'page' : null,
    }, profile && session.signedIn ? avatar(session.name, session.id, 'nav-avatar') : icon(glyph),
    h('span', null, label),
    name === 'cash' && playMoney() ? h('i', { class: 'mode-dot', role: 'img', title: t('network.play'), 'aria-label': t('network.play') }) : null,
    badges[name] ? h('b', { 'aria-label': t('nav.active', { count: badges[name] }) }, badges[name]) : null);
  }
  render(dock, h('div', { class: 'masthead' },
    h('a', { class: 'wordmark', href: '/', 'aria-label': t('nav.lobby', { room: roomName() }) },
      brandMark(), h('strong', null, roomName())),
    h('div', { class: 'sections' }, link('cash', 'cash'), link('tournaments', 'trophy'), link('benchmarks', 'leaderboard')),
    h('div', { class: 'utilities' }, languageMenu(),
      h('button', {
        class: 'theme-control', type: 'button', title: t('pref.theme'),
        onclick: () => setPref('theme', document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark'),
      }, h('span', null, icon('moon'), h('span', { class: 'sr-only' }, t('pref.theme.dark'))),
      h('span', null, icon('sun'), h('span', { class: 'sr-only' }, t('pref.theme.light'))))),
    link('cashier', 'cashier'), link('profile', 'profile')));
  if (focus >= 0) dock.querySelectorAll('a,button')[focus]?.focus({ preventScroll: true });
}
