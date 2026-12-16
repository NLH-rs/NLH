import { h } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { tileSkeleton } from '../screens/lobby.js';
import { sk, skeleton, skRow } from './components.js';

/** The first paint, while the room's assets load: the screen's shape, not a blank floor. */
export function bootSkeleton(route) {
  if (route.name === 'lobby') {
    return skeleton(t('boot.lobby'), [
      h(
        'div',
        { class: 'lobby' },
        h('div', { class: 'lobby-tools' }, sk('btn', 'tools-sk-search'), sk('btn', 'tools-sk-seg'), sk('btn', 'tools-sk-view'), h('div', { class: 'sk-row tools-sk-nets' }, sk('pill'), sk('pill'), sk('pill'))),
        h('div', { class: 'lobby-main' }, h('div', { class: 'lobby-list' }, h('div', { class: 'lobby-grid' }, Array.from({ length: 6 }, () => tileSkeleton(route.section))))),
      ),
    ], 'boot-skeleton');
  }
  if (route.name === 'table' || route.name === 'tournament-table' || route.name === 'hand') {
    return skeleton(t('boot.table'), [h('div', { class: 'stage-skeleton' }, sk('circle', 'sk-felt'))], 'boot-skeleton');
  }
  return skeleton(t('common.loading'), [h('div', { class: 'page' }, h('div', { class: 'sk-stack' }, sk('line', 'xl w-40'), sk('line', 'w-70')), sk('btn'), h('div', { class: 'card' }, Array.from({ length: 4 }, () => skRow())))], 'boot-skeleton');
}
