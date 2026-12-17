// Start-up and the app shell: the dock, screen mounting and the network bar.

import { h, render } from './js/core/dom.js';
import { localeChanged, t } from './js/core/i18n.js';
import { refreshMeta, setMeta } from './js/core/meta.js';
import { live } from './js/core/live.js';
import { modeChanged } from './js/core/mode.js';
import './js/core/prefs.js';
import { applyRoomDocument, loadRoom, roomChanged } from './js/core/room.js';
import { isPrivate, parse, routeChanged } from './js/core/router.js';
import { sessionChanged } from './js/core/session.js';
import { account, loadAssets, startSync } from './js/core/store.js';
import { followDeposits } from './js/core/deposit-watch.js';
import { fail } from './js/ui/components.js';
import { announceDeposits } from './js/ui/deposit-status.js';
import { bootSkeleton } from './js/ui/boot.js';
import { roomName } from './js/ui/brand.js';
import { paintDock } from './js/ui/dock.js';
import { siteFooter } from './js/ui/footer.js';
import { icon } from './js/ui/icons.js';
import { mountAdmin } from './js/screens/admin.js';
import { mountAuthorize } from './js/screens/authorize.js';
import { mountBenchmarks } from './js/screens/benchmarks.js';
import { mountCashier } from './js/screens/cashier.js';
import { mountHand } from './js/screens/hand.js';
import { mountLegal } from './js/screens/legal.js';
import { mountNotFound } from './js/screens/notfound.js';
import { mountPlayer } from './js/screens/player.js';
import { mountLobby } from './js/screens/lobby.js';
import { mountProfile } from './js/screens/profile.js';
import { mountTable } from './js/screens/table.js';
import { mountTournament } from './js/screens/tournament.js';

/** How long first render waits for room branding before it repaints when the branding arrives. */
const BRANDING_GRACE_MS = 800;

const SCREENS = {
  admin: mountAdmin,
  benchmarks: mountBenchmarks,
  lobby: mountLobby,
  tournament: mountTournament,
  table: mountTable,
  'tournament-table': mountTable,
  cashier: mountCashier,
  profile: mountProfile,
  hand: mountHand,
  player: mountPlayer,
  privacy: mountLegal,
  terms: mountLegal,
  notfound: mountNotFound,
  authorize: mountAuthorize,
};

/** Screens that own the whole viewport (no navigation dock). */
const IMMERSIVE = new Set(['table', 'tournament-table', 'hand']);

/** Screens that are one step of a flow started elsewhere: no navigation dock, but they scroll. */
const FOCUSED = new Set(['authorize']);

const PAGE_TITLES = { privacy: 'title.privacy', terms: 'title.terms', admin: 'admin.title', benchmarks: 'benchmark.title', tournament: 'title.tournament', table: 'title.table', 'tournament-table': 'title.tournamentTable', hand: 'title.hand', player: 'title.player', cashier: 'title.cashier', profile: 'title.profile', notfound: 'title.notFound', authorize: 'title.authorize' };

/** The route's title, description and canonical link, until its screen knows more. */
function routeMeta(route) {
  const tournaments = route.name === 'lobby' && route.section === 'tournaments';
  const title = route.name === 'lobby' ? t(tournaments ? 'title.tournaments' : route.game ? 'title.cashGame' : 'title.cashGames') : t(PAGE_TITLES[route.name]);
  const legal = route.name === 'privacy' || route.name === 'terms';
  const description = route.name === 'lobby' ? t(tournaments ? 'meta.tournaments' : 'meta.cash') : legal ? t(`meta.${route.name}`, { room: roomName() }) : null;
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

function show(route, { navigation = false, scroll = true } = {}) {
  app.classList.toggle('immersive', IMMERSIVE.has(route.name));
  app.classList.toggle('focused', FOCUSED.has(route.name));
  paintDock(dock, route);
  routeMeta(route);
  if (current?.name === route.name && current.screen.update?.(route) === true) {
    if (navigation && scroll) screenEl.scrollTop = 0;
    return;
  }
  current?.screen.destroy?.();
  const host = h('div', { class: `screen-host screen-${route.name}` });
  // Every page that scrolls ends with the legal links and the source: one footer, not one per screen.
  render(screenEl, host, IMMERSIVE.has(route.name) ? null : siteFooter());
  current = { name: route.name, screen: SCREENS[route.name](host, route) ?? {} };
  screenEl.scrollTop = 0;
  // A new page by link or back/forward: keyboard and screen-reader users start at its top.
  if (navigation) screenEl.focus({ preventScroll: true });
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
  // Room branding, the asset catalogue and the account/live feeds all start at
  // once. The screen waits for the assets (it cannot format money without them)
  // and, for a short grace period, the branding, never for one after the other.
  const roomReady = loadRoom();
  const assetsReady = loadAssets().catch(fail);
  // Before the first account read, so that read is the baseline and later deposits are announced.
  followDeposits(account);
  announceDeposits();
  startSync();
  await Promise.all([assetsReady, Promise.race([roomReady, new Promise((resolve) => setTimeout(resolve, BRANDING_GRACE_MS))])]);
  routeChanged.on((route, info) => show(route, info));
  // A new name or logo: repaint the dock and remount the screen with it.
  roomChanged.on(() => {
    refreshMeta();
    paintDock(dock, parse());
    // The operator screen doesn't use room branding. A late branding reply
    // must not interrupt token entry or discard an unlocked dashboard.
    if (current?.name === 'admin') return;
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
  modeChanged.on(() => paintDock(dock, parse()));
  account.changed.on(() => paintDock(dock, parse()));
  show(parse());
}

start();
