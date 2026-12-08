// Start-up and the app shell: the dock, screen mounting and the network bar.

import { h, render } from './js/core/dom.js';
import { live } from './js/core/live.js';
import './js/core/prefs.js';
import { applyRoomDocument, loadRoom, roomChanged } from './js/core/room.js';
import { parse, routeChanged } from './js/core/router.js';
import { sessionChanged } from './js/core/session.js';
import { account, loadAssets, startSync } from './js/core/store.js';
import { fail, sk, skeleton, skRow } from './js/ui/components.js';
import { paintDock } from './js/ui/dock.js';
import { mountCashier } from './js/screens/cashier.js';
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
};

const app = document.getElementById('app');
const screenEl = document.getElementById('screen');
const dock = document.getElementById('dock');
const netbar = document.getElementById('netbar');

let current = null; // { name, screen }

function show(route) {
  const immersive = route.name === 'table' || route.name === 'tournament-table';
  app.classList.toggle('immersive', immersive);
  paintDock(dock, route);
  if (current?.name === route.name && current.screen.update?.(route) === true) return;
  current?.screen.destroy?.();
  const host = h('div', { class: `screen-host screen-${route.name}` });
  render(screenEl, host);
  current = { name: route.name, screen: SCREENS[route.name](host, route) ?? {} };
  screenEl.scrollTop = 0;
}

/** The first paint, while the room's assets load: the screen's shape, not a blank floor. */
function bootSkeleton(route) {
  if (route.name === 'lobby') {
    return skeleton('Opening the lobby', [
      h(
        'div',
        { class: 'lobby' },
        h('header', { class: 'lobby-head' }, sk('circle'), sk('btn', 'lobby-switch'), sk('circle')),
        h('div', { class: 'lobby-tools' }, sk('btn'), h('div', { class: 'sk-row' }, sk('pill'), sk('pill'), sk('pill')), sk('btn')),
        h('div', { class: 'lobby-main' }, h('div', { class: 'lobby-list' }, h('div', { class: 'lobby-grid' }, Array.from({ length: 6 }, () => tileSkeleton(route.section))))),
      ),
    ], 'boot-skeleton');
  }
  if (route.name === 'table' || route.name === 'tournament-table') {
    return skeleton('Opening the table', [h('div', { class: 'stage-skeleton' }, sk('circle', 'sk-felt'))], 'boot-skeleton');
  }
  return skeleton('Loading', [h('div', { class: 'page' }, h('div', { class: 'sk-stack' }, sk('line', 'xl w-40'), sk('line', 'w-70')), sk('btn'), h('div', { class: 'card' }, Array.from({ length: 4 }, () => skRow())))], 'boot-skeleton');
}

function paintNetbar(status) {
  netbar.hidden = status === 'live';
  netbar.dataset.status = status;
  netbar.textContent =
    status === 'connecting' ? 'Connecting to the room…' : 'Live updates paused: reconnecting. The table refreshes every few seconds.';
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
  app.classList.toggle('immersive', first.name === 'table' || first.name === 'tournament-table');
  paintDock(dock, first);
  render(screenEl, bootSkeleton(first));
  applyRoomDocument();
  // The room's look and the assets load together; the room never blocks start-up.
  const roomReady = loadRoom();
  try {
    await loadAssets();
  } catch (error) {
    fail(error);
  }
  await Promise.race([roomReady, new Promise((resolve) => setTimeout(resolve, 1500))]);
  startSync();
  routeChanged.on(show);
  // A new name or logo: repaint the dock and remount the screen with it.
  roomChanged.on(() => {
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
