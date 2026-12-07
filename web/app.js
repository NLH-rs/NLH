import { unauthorized } from './js/api.js';
import { h, link, render } from './js/dom.js';
import { assetLabel, fmtInt } from './js/format.js';
import { live } from './js/live.js';
import { mountAccount } from './js/pages/account.js';
import { mountLobby } from './js/pages/lobby.js';
import { mountCashTable, mountTournamentTable } from './js/pages/table.js';
import { mountTournament } from './js/pages/tournament.js';
import { mountWallet } from './js/pages/wallet.js';
import { changed, session } from './js/session.js';
import { events, loadAssets, store, syncAccount } from './js/store.js';
import { fail, notify } from './js/toast.js';

const UUID = '([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})';
const ROUTES = [
  { pattern: /^\/(?:lobby)?$/, nav: 'lobby', title: 'Lobby', mount: mountLobby },
  { pattern: /^\/account$/, nav: 'account', title: 'Account', mount: mountAccount },
  { pattern: /^\/wallet$/, nav: 'wallet', title: 'Wallet', mount: mountWallet },
  { pattern: new RegExp(`^/table/${UUID}$`, 'i'), nav: 'lobby', title: 'Table', mount: mountCashTable },
  { pattern: new RegExp(`^/tournament/${UUID}$`, 'i'), nav: 'lobby', title: 'Tournament', mount: mountTournament },
  { pattern: new RegExp(`^/tournament/${UUID}/table/(\\d+)$`, 'i'), nav: 'lobby', title: 'Tournament table', mount: mountTournamentTable },
];

const view = document.getElementById('view');
const navLinks = document.querySelectorAll('nav a[data-nav]');
const userBox = document.getElementById('user');
const connection = document.getElementById('connection');
let current = null;

function route() {
  current?.destroy();
  current = null;
  const path = location.hash.slice(1) || '/';
  view.replaceChildren();
  for (const r of ROUTES) {
    const match = r.pattern.exec(path);
    if (!match) continue;
    document.title = `${r.title} · No-Limit Hold'em`;
    for (const a of navLinks) {
      if (a.dataset.nav === r.nav) a.setAttribute('aria-current', 'page');
      else a.removeAttribute('aria-current');
    }
    current = r.mount(view, ...match.slice(1));
    view.focus({ preventScroll: true });
    return;
  }
  document.title = "Not found · No-Limit Hold'em";
  for (const a of navLinks) a.removeAttribute('aria-current');
  view.append(h('section', { class: 'card-panel' }, h('h1', null, 'Page not found'), h('p', null, link('#/lobby', 'Back to the lobby'), '.')));
}

function drawUser() {
  if (!session.signedIn) {
    render(userBox, link('#/account', 'Sign in'));
    return;
  }
  const balances = store.account
    ? store.assets.map((a) => h('span', { class: 'chip-balance', title: `${assetLabel(a)} balance` }, `${a.symbol}${a.chain ? ` · ${a.chain.split(' ')[0]}` : ''} ${fmtInt(store.balance(a.id))}`))
    : [];
  render(userBox, link('#/account', session.name), balances);
}

const LABELS = { live: 'Live', connecting: 'Connecting', polling: 'Polling' };
function drawConnection() {
  connection.textContent = LABELS[live.status];
  connection.dataset.status = live.status;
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
  drawConnection();
  try {
    await loadAssets();
  } catch (error) {
    notify('Could not load the game configuration. Retrying…');
    await new Promise((resolve) => setTimeout(resolve, 3000));
    return start();
  }
  live.restart();
  syncAccount();
  route();
}

start();
