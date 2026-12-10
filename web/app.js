// Start-up and the app shell: the dock, screen mounting and the network bar.

import { h, render } from './js/core/dom.js';
import { refreshMeta, setMeta } from './js/core/meta.js';
import { live } from './js/core/live.js';
import './js/core/prefs.js';
import { applyRoomDocument, loadRoom, roomChanged } from './js/core/room.js';
import { isPrivate, parse, routeChanged } from './js/core/router.js';
import { sessionChanged } from './js/core/session.js';
import { account, loadAssets, startSync } from './js/core/store.js';
import { fail, sk, skeleton, skRow } from './js/ui/components.js';
import { paintDock } from './js/ui/dock.js';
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

const PAGE_TITLES = { lobby: null, tournament: 'Tournament', table: 'Cash table', 'tournament-table': 'Tournament table', hand: 'Hand replay', player: 'Player', cashier: 'Cashier', profile: 'Profile', notfound: 'Page not found', authorize: 'Connect an AI agent' };

/** The route's title, description and canonical link, until its screen knows more. */
function routeMeta(route) {
  const title = route.name === 'lobby' ? (route.section === 'tournaments' ? 'Tournaments' : route.game ? 'Cash game' : 'Cash games') : PAGE_TITLES[route.name];
  const description = route.name === 'lobby' ? (route.section === 'tournaments' ? 'Freezeout poker tournaments, from heads-up sit and go to multi-table events.' : 'No-Limit Hold\'em cash games: pick your stakes and take a seat in seconds.') : null;
  setMeta({ title, description, path: route.canonical, noindex: isPrivate(route) || route.name === 'notfound' });
}

const app = document.getElementById('app');
const screenEl = document.getElementById('screen');
const dock = document.getElementById('dock');
const netbar = document.getElementById('netbar');

let current = null; // { name, screen }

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
    return skeleton('Opening the lobby', [
      h(
        'div',
        { class: 'lobby' },
        h('header', { class: 'lobby-head' }, sk('circle'), sk('btn', 'lobby-switch'), sk('circle', 'lobby-profile')),
        h('div', { class: 'lobby-tools' }, h('div', { class: 'tools-bar' }, sk('btn')), h('div', { class: 'tools-more' }, h('div', { class: 'sk-row' }, sk('pill'), sk('pill'), sk('pill')), sk('btn'))),
        h('div', { class: 'lobby-main' }, h('div', { class: 'lobby-list' }, h('div', { class: 'lobby-grid' }, Array.from({ length: 6 }, () => tileSkeleton(route.section))))),
      ),
    ], 'boot-skeleton');
  }
  if (route.name === 'table' || route.name === 'tournament-table' || route.name === 'hand') {
    return skeleton('Opening the table', [h('div', { class: 'stage-skeleton' }, sk('circle', 'sk-felt'))], 'boot-skeleton');
  }
  return skeleton('Loading', [h('div', { class: 'page' }, h('div', { class: 'sk-stack' }, sk('line', 'xl w-40'), sk('line', 'w-70')), sk('btn'), h('div', { class: 'card' }, Array.from({ length: 4 }, () => skRow())))], 'boot-skeleton');
}

function paintNetbar(status) {
  netbar.hidden = status === 'live';
  netbar.dataset.status = status;
  netbar.textContent =
    status === 'connecting' ? 'Connecting to the room...' : 'Live updates paused: reconnecting. The table refreshes every few seconds.';
}

async function start() {
  // The netbar only appears when push is degraded, after a grace period.
  let netTimer = null;
  live.statusChanged.on((status) => {
    clearTimeout(netTimer);
    if (status === 'live') paintNetbar(status);
    else netTimer = setTimeout(() => paintNetbar(live.status), 2500);
  });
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
  sessionChanged.on(() => paintDock(dock, parse()));
  account.changed.on(() => paintDock(dock, parse()));
  show(parse());
}

start();
