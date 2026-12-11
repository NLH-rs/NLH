// The main navigation: a floating dock at the bottom of phones that becomes
// a slim rail on the left of wide screens. Hidden at the table, which owns
// the whole screen.

import { h, render } from '../core/dom.js';
import { locale, t } from '../core/i18n.js';
import { roomLogo } from '../core/room.js';
import { session } from '../core/session.js';
import { account } from '../core/store.js';
import { brandMark, roomName } from './brand.js';
import { avatar } from './components.js';
import { icon } from './icons.js';

// Each item's text is the message `nav.<key>`.
const ITEMS = [
  { key: 'cash', icon: 'cash', href: '/cash' },
  { key: 'tournaments', icon: 'trophy', href: '/tournaments' },
  { key: 'cashier', icon: 'cashier', href: '/cashier' },
  { key: 'profile', icon: 'profile', href: '/profile' },
];

function activeKey(route) {
  if (route.name === 'lobby') return route.section;
  if (route.name === 'tournament') return 'tournaments';
  return route.name;
}

export function paintDock(dock, route) {
  const active = activeKey(route);
  const me = account.value?.me;
  const seated = me?.games?.tables?.length ?? 0;
  const entered = me?.games?.tournaments?.length ?? 0;
  const pending = (account.value?.withdrawals ?? []).filter((w) => ['pending', 'signed', 'broadcast'].includes(w.status)).length;
  const badges = { cash: seated, tournaments: entered, cashier: pending };
  const key = JSON.stringify([locale(), active, roomName(), roomLogo(), session.id, session.name, seated, entered, pending]);
  if (dock.dataset.key === key) return;
  dock.dataset.key = key;
  const focusedHref = dock.contains(document.activeElement) ? document.activeElement.href : null;
  render(
    dock,
    h('a', { class: 'dock-brand', href: '/', 'aria-label': t('nav.lobby', { room: roomName() }) }, brandMark()),
    h(
      'ul',
      { class: 'dock-items' },
      ITEMS.map((item) =>
        h(
          'li',
          null,
          h(
            'a',
            { class: 'dock-item', href: item.href, 'aria-current': item.key === active ? 'page' : null },
            item.key === 'profile' && session.signedIn ? avatar(session.name, session.id, 'dock-avatar') : icon(item.icon),
            h('span', { class: 'dock-label' }, item.key === 'profile' && !session.signedIn ? t('nav.join') : t(`nav.${item.key}`)),
            badges[item.key] ? h('span', { class: 'dock-badge', 'aria-label': t('nav.active', { count: badges[item.key] }) }, String(badges[item.key])) : null,
          ),
        ),
      ),
    ),
  );
  if (focusedHref) Array.from(dock.querySelectorAll('a')).find((link) => link.href === focusedHref)?.focus({ preventScroll: true });
}
