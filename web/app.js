// Start-up and the app shell: the dock, screen mounting and the network bar.

import { h, render } from './js/core/dom.js';
import { live } from './js/core/live.js';
import './js/core/prefs.js';
import { parse, routeChanged } from './js/core/router.js';
import { sessionChanged } from './js/core/session.js';
import { account, loadAssets, startSync } from './js/core/store.js';
import { fail } from './js/ui/components.js';
import { paintDock } from './js/ui/dock.js';
import { mountCashier } from './js/screens/cashier.js';
import { mountLobby } from './js/screens/lobby.js';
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
  try {
    await loadAssets();
  } catch (error) {
    fail(error);
  }
  startSync();
  routeChanged.on(show);
  sessionChanged.on(() => paintDock(dock, parse()));
  account.changed.on(() => paintDock(dock, parse()));
  show(parse());
}

start();
