// Start-up and the app shell: the dock, screen mounting and the network bar.

import { h, render } from './js/core/dom.js';
import { localeChanged, t } from './js/core/i18n.js';
import { refreshMeta, setMeta } from './js/core/meta.js';
import { live } from './js/core/live.js';
import './js/core/prefs.js';
import { applyRoomDocument, loadRoom, roomChanged } from './js/core/room.js';
import { isPrivate, parse, routeChanged } from './js/core/router.js';
import { sessionChanged } from './js/core/session.js';
import { account, loadAssets, startSync } from './js/core/store.js';
import { fail, sk, skeleton, skRow } from './js/ui/components.js';
import { paintDock } from './js/ui/dock.js';
import { icon } from './js/ui/icons.js';
import { mountAuthorize } from './js/screens/authorize.js';
import { mountCashier } from './js/screens/cashier.js';
import { mountHand } from './js/screens/hand.js';
import { mountNotFound } from './js/screens/notfound.js';
import { mountPlayer } from './js/screens/player.js';
import { mountLobby, tileSkeleton } from './js/screens/lobby.js';
import { mountProfile } from './js/screens/profile.js';
import { mountTable } from './js/screens/table.js';
import { mountTournament } from './js/screens/tournament.js';

const SCREENS = {
  lobby: mountLobby,
  tournament: mountTournament,
  table: mountTable,
  'tournament-table': mountTable,
  cashier: mountCashier,
  profile: mountProfile,
  hand: mountHand,
  player: mountPlayer,
  notfound: mountNotFound,
  authorize: mountAuthorize,
};

/** Screens that own the whole viewport (no navigation dock). */
const IMMERSIVE = new Set(['table', 'tournament-table', 'hand']);

/** Screens that are one step of a flow started elsewhere: no navigation dock, but they scroll. */
const FOCUSED = new Set(['authorize']);

const PAGE_TITLES = { tournament: 'title.tournament', table: 'title.table', 'tournament-table': 'title.tournamentTable', hand: 'title.hand', player: 'title.player', cashier: 'title.cashier', profile: 'title.profile', notfound: 'title.notFound', authorize: 'title.authorize' };

/** The route's title, description and canonical link, until its screen knows more. */
function routeMeta(route) {
  const tournaments = route.name === 'lobby' && route.section === 'tournaments';
  const title = route.name === 'lobby' ? t(tournaments ? 'title.tournaments' : route.game ? 'title.cashGame' : 'title.cashGames') : t(PAGE_TITLES[route.name]);
  const description = route.name === 'lobby' ? t(tournaments ? 'meta.tournaments' : 'meta.cash') : null;
  setMeta({ title, description, path: route.canonical, noindex: isPrivate(route) || route.name === 'notfound' });
}

const app = document.getElementById('app');
const screenEl = document.getElementById('screen');
const dock = document.getElementById('dock');
const netbar = document.getElementById('netbar');

let current = null; // { name, screen }

/** The shell's own words: the skip link and the navigation's name. They are static markup, so they are set here. */
function paintChrome() {
  document.querySelector('.skip-link')?.replaceChildren(t('a11y.skip'));
  dock.setAttribute('aria-label', t('nav.main'));
}

function show(route, { navigation = false } = {}) {
  app.classList.toggle('immersive', IMMERSIVE.has(route.name));
  app.classList.toggle('focused', FOCUSED.has(route.name));
  paintDock(dock, route);
  routeMeta(route);
  if (current?.name === route.name && current.screen.update?.(route) === true) {
    if (navigation) screenEl.scrollTop = 0;
    return;
  }
  current?.screen.destroy?.();
  const host = h('div', { class: `screen-host screen-${route.name}` });
  render(screenEl, host);
  current = { name: route.name, screen: SCREENS[route.name](host, route) ?? {} };
  screenEl.scrollTop = 0;
  // A new page by link or back/forward: keyboard and screen-reader users start at its top.
  if (navigation) screenEl.focus({ preventScroll: true });
}

/** The first paint, while the room's assets load: the screen's shape, not a blank floor. */
function bootSkeleton(route) {
  if (route.name === 'lobby') {
    return skeleton(t('boot.lobby'), [
      h(
        'div',
        { class: 'lobby' },
        h('div', { class: 'lobby-tools' }, sk('btn', 'tools-sk-search'), sk('btn', 'tools-sk-seg'), sk('btn', 'tools-sk-sort'), h('div', { class: 'sk-row tools-sk-nets' }, sk('pill'), sk('pill'), sk('pill'))),
        h('div', { class: 'lobby-main' }, h('div', { class: 'lobby-list' }, h('div', { class: 'lobby-grid' }, Array.from({ length: 6 }, () => tileSkeleton(route.section))))),
      ),
    ], 'boot-skeleton');
  }
  if (route.name === 'table' || route.name === 'tournament-table' || route.name === 'hand') {
    return skeleton(t('boot.table'), [h('div', { class: 'stage-skeleton' }, sk('circle', 'sk-felt'))], 'boot-skeleton');
  }
  return skeleton(t('common.loading'), [h('div', { class: 'page' }, h('div', { class: 'sk-stack' }, sk('line', 'xl w-40'), sk('line', 'w-70')), sk('btn'), h('div', { class: 'card' }, Array.from({ length: 4 }, () => skRow())))], 'boot-skeleton');
}

function paintNetbar(status) {
  netbar.hidden = status === 'live';
  netbar.dataset.status = status;
  render(netbar, icon('wifi_off'), t(status === 'connecting' ? 'net.connecting' : 'net.reconnecting'));
}

async function start() {
  // The netbar only appears when push is degraded, after a grace period.
  let netTimer = null;
  live.statusChanged.on((status) => {
    clearTimeout(netTimer);
    if (status === 'live') paintNetbar(status);
    else netTimer = setTimeout(() => paintNetbar(live.status), 2500);
  });
  paintChrome();
  const first = parse();
  app.classList.toggle('immersive', IMMERSIVE.has(first.name));
  app.classList.toggle('focused', FOCUSED.has(first.name));
  paintDock(dock, first);
  render(screenEl, bootSkeleton(first));
  applyRoomDocument();
  routeMeta(first);
  // Load room branding and assets in parallel so branding cannot delay startup.
  const roomReady = loadRoom();
  try {
    await loadAssets();
  } catch (error) {
    fail(error);
  }
  await Promise.race([roomReady, new Promise((resolve) => setTimeout(resolve, 1500))]);
  startSync();
  routeChanged.on((route, info) => show(route, info));
  // A new name or logo: repaint the dock and remount the screen with it.
  roomChanged.on(() => {
    refreshMeta();
    paintDock(dock, parse());
    if (current) {
      current.screen.destroy?.();
      current = null;
      show(parse());
    }
  });
  // A new language: the shell's words, the title, the dock and the screen are built again, in place.
  localeChanged.on(() => {
    const scroll = screenEl.scrollTop;
    const focusKey = document.activeElement?.closest?.('[data-focus-key]')?.dataset.focusKey;
    paintChrome();
    delete dock.dataset.key;
    paintDock(dock, parse());
    if (!netbar.hidden) paintNetbar(live.status);
    current?.screen.destroy?.();
    current = null;
    show(parse());
    // The visitor changed the language with a control that has just been rebuilt: keep their place.
    screenEl.scrollTop = scroll;
    if (focusKey) screenEl.querySelector(`[data-focus-key="${focusKey}"]`)?.focus({ preventScroll: true });
  });
  sessionChanged.on(() => paintDock(dock, parse()));
  account.changed.on(() => paintDock(dock, parse()));
  show(parse());
}

start();
