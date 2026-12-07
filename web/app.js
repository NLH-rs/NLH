import { unauthorized } from './js/api.js';
import { h, link, render } from './js/dom.js';
import { live } from './js/live.js';
import { mountAccount } from './js/pages/account.js';
import { mountLobby } from './js/pages/lobby.js';
import { mountCashTable, mountTournamentTable } from './js/pages/table.js';
import { mountTournament } from './js/pages/tournament.js';
import { mountWallet } from './js/pages/wallet.js';
import { prefs, prefsChanged } from './js/prefs.js';
import { changed, session } from './js/session.js';
import { events, loadAssets, syncAccount } from './js/store.js';
import { fail, notify } from './js/toast.js';
import { icon } from './js/ui.js';

const UUID = '([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})';
const ROUTES = [
  { pattern: /^\/(?:lobby)?$/, nav: 'lobby', title: 'Cash games', mount: (root) => mountLobby(root, 'cash') },
  { pattern: /^\/tournaments$/, nav: 'tournaments', title: 'Tournaments', mount: (root) => mountLobby(root, 'tournaments') },
  { pattern: /^\/account$/, nav: 'account', title: 'Account', mount: mountAccount },
  { pattern: /^\/wallet$/, nav: 'wallet', title: 'Wallet', mount: mountWallet },
  { pattern: new RegExp(`^/table/${UUID}$`, 'i'), nav: 'lobby', title: 'Table', mount: mountCashTable },
  { pattern: new RegExp(`^/tournament/${UUID}$`, 'i'), nav: 'tournaments', title: 'Tournament', mount: mountTournament },
  { pattern: new RegExp(`^/tournament/${UUID}/table/(\\d+)$`, 'i'), nav: 'tournaments', title: 'Tournament table', mount: mountTournamentTable },
];
const TABS = [
  { nav: 'lobby', href: '#/lobby', label: 'Cash', icon: 'cards' },
  { nav: 'tournaments', href: '#/tournaments', label: 'Tournaments', icon: 'trophy' },
  { nav: 'wallet', href: '#/wallet', label: 'Wallet', icon: 'wallet' },
  { nav: 'account', href: '#/account', label: 'Account', icon: 'user' },
];

const view = document.getElementById('view');
const userPill = document.getElementById('user');
const connection = document.getElementById('connection');
const themeButton = document.getElementById('theme');
const tabbar = document.getElementById('tabbar');
render(tabbar, TABS.map((t) => h('a', { href: t.href, 'data-nav': t.nav }, icon(t.icon), t.label)));
const navLinks = document.querySelectorAll('a[data-nav]');
let current = null;

function route() {
  current?.destroy();
  current = null;
  const path = location.hash.slice(1) || '/';
  view.replaceChildren();
  for (const r of ROUTES) {
    const match = r.pattern.exec(path);
    if (!match) continue;
    document.title = `${r.title} · NLH Poker`;
    for (const a of navLinks) {
      if (a.dataset.nav === r.nav) a.setAttribute('aria-current', 'page');
      else a.removeAttribute('aria-current');
    }
    current = r.mount(view, ...match.slice(1));
    view.focus({ preventScroll: true });
    return;
  }
  document.title = 'Not found · NLH Poker';
  view.append(h('div', { class: 'page' }, h('section', { class: 'panel' }, h('h1', null, 'Page not found'), h('p', null, link('#/lobby', 'Back to the lobby')))));
}

function drawUser() {
  userPill.textContent = session.signedIn ? session.name : 'Sign in';
}

function drawTheme() {
  const next = prefs.theme === 'dark' ? 'light' : 'dark';
  render(themeButton, icon(next === 'light' ? 'sun' : 'moon'));
  themeButton.setAttribute('aria-label', `Switch to the ${next} theme`);
}
themeButton.addEventListener('click', () => {
  prefs.theme = prefs.theme === 'dark' ? 'light' : 'dark';
});
prefsChanged.on(drawTheme);

const LABELS = { live: 'Live', connecting: 'Connecting', polling: 'Reconnecting (polling)' };
function drawConnection() {
  connection.dataset.status = live.status;
  connection.title = LABELS[live.status];
  connection.setAttribute('aria-label', LABELS[live.status]);
}

unauthorized.on(() => {
  session.end();
  fail(new Error('Your token is no longer valid. Please sign in again.'));
});

changed.on(() => {
  live.restart();
  syncAccount();
  drawUser();
  route();
});
events.on((name) => name === 'account' && drawUser());
live.statusChanged.on(drawConnection);
window.addEventListener('hashchange', route);

async function start() {
  drawUser();
  drawTheme();
  drawConnection();
  try {
    await loadAssets();
  } catch {
    notify('Could not load the game configuration. Retrying…');
    await new Promise((resolve) => setTimeout(resolve, 3000));
    return start();
  }
  live.restart();
  syncAccount();
  route();
}

start();
