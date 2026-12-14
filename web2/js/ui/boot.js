// Before the room/assets request returns, use the same parts and grid
// tracks as the mounted screens. Do not start any account or game feeds.
import { h } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { session } from '../core/session.js';
import { cashierSkeleton } from '../screens/cashier.js';
import { tileSkeleton } from '../screens/lobby.js';
import { loadingPlayer } from '../screens/player.js';
import { tournamentSkeleton } from '../screens/tournament.js';
import { roomTagline } from './brand.js';
import { sk, skRow, stageSkeleton } from './components.js';

const block = (name, ...children) => h('div', { class: name }, children);
const tabs = (n = 3) => block('sk-tabs', Array.from({ length: n }, () => sk('line')));
const join = () => block('card', skRow('circle', ['xl w-70', 'w-80']), sk('line'), sk('btn'), sk('btn', 'lg'), sk('line', 'w-50'));

export function bootSkeleton(route) {
  const wrap = (name, ...children) => h('div', { class: name, 'aria-busy': 'true', 'aria-label': t(route.name === 'lobby' ? 'boot.lobby' : 'common.loading'), role: 'status' }, children);
  switch (route.name) {
    case 'lobby':
      return wrap('catalog',
        block(`poster poster-${route.section}`, block('poster-type', h('p', null, roomTagline()),
          h('h1', null, t(route.section === 'cash' ? 'title.cashGames' : 'title.tournaments')), block('totals', sk('line', 'w-60')))),
        block('catalog-tools', sk('btn', 'search'), sk('btn', 'format-picker'), sk('btn'), sk('btn', 'practice'), sk('btn', 'view-switch')),
        block('network-strip', block('sk-row', Array.from({ length: 5 }, () => sk('pill')))),
        block('tickets', Array.from({ length: 8 }, tileSkeleton)));
    case 'tournament': {
      const { header, action, tabs, levels } = tournamentSkeleton();
      return wrap('page tourney-page', block('tourney-hero', header), block('tourney-cta', action),
        block('tourney-tabs', tabs), block('tourney-body', levels));
    }
    case 'cashier':
      return wrap('page cashier', block('cashier-head', h('h1', null, t('title.cashier')), block('cashier-tabs', tabs(4))),
        block('cashier-body', session.signedIn ? cashierSkeleton(route.tab, route.params.get('asset')) : join()));
    case 'player':
      return wrap('page player-page', loadingPlayer(route.id === session.id));
    case 'profile':
      return wrap('page profile', session.signedIn && block('card identity', sk('circle', 'xl'), skRow(), sk('btn')),
        tabs(2), block('profile-columns', session.signedIn ? block('card', skRow(), sk('btn'), sk('btn')) : join(),
          block('card', sk('line', 'lg w-60'), sk('box'), sk('btn'), sk('line', 'w-80'))));
    case 'hand':
      return wrap('replay-screen loading',
        block('tbar rbar', sk('circle'), block('tbar-title rbar-title', sk('line'), sk('line')), sk('circle')),
        block('rmain', block('rstage-col', block('stage', stageSkeleton(t('replay.opening'))), block('rcaption', sk('line'))),
          block('rside', block('pane-bar', sk('line', 'w-50')),
            block('rlog-box', Array.from({ length: 6 }, () => block('sk-row', sk('line', 'rlog-n'), sk('line', 'w-60')))))),
        block('rcontrols', block('rscrub-row', sk('line'), sk('line', 'w-20')),
          block('rbuttons', sk('circle'), sk('circle'), sk('circle', 'lg'), sk('circle'), sk('circle'))));
    case 'table':
    case 'tournament-table':
      return wrap('table-screen', block('stage', stageSkeleton(t('boot.table'))),
        block('tbar tbar-float', sk('circle'), sk('circle')),
        block('actions', block('act-head', sk('line', 'w-40'), sk('line', 'w-20')),
          block('act-body', block('act-row', sk('btn', 'act-sk'), sk('btn', 'act-sk'), sk('btn', 'act-sk')))));
    case 'authorize':
      return wrap('page auth-page', block('auth-card', skRow(), skRow(), sk('line', 'w-80'), sk('line', 'w-60'), sk('btn', 'lg')));
    default:
      return wrap('page', block('card', sk('line', 'lg w-60'), sk('line', 'w-80'), sk('btn')));
  }
}
