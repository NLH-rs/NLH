// The screen for a path that is not a route. The host answers every path with
// index.html (a static host cannot send a 404 for the app's own paths), so the
// page marks itself noindex.

import { h, render } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { setMeta } from '../core/meta.js';
import { button } from '../ui/button.js';
import { emptyState } from '../ui/components.js';

export function mountNotFound(root) {
  render(root, h('div', { class: 'page' }, emptyState({ iconName: 'search', title: t('notfound.title'), text: t('notfound.text', { path: location.pathname }), action: button({ label: t('common.backToLobby'), icon: 'cash', variant: 'primary', collapse: false, href: '/' }) })));
  setMeta({ title: t('notfound.title'), noindex: true });
}
