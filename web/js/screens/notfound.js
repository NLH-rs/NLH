// The screen for a path that is not a route. The host answers every path with
// index.html (a static host cannot send a 404 for the app's own paths), so the
// page marks itself noindex.

import { h, render } from '../core/dom.js';
import { setMeta } from '../core/meta.js';
import { emptyState } from '../ui/components.js';

export function mountNotFound(root) {
  render(root, h('div', { class: 'page' }, emptyState({ iconName: 'search', title: 'Page not found', text: `Nothing lives at ${location.pathname}.`, action: h('a', { class: 'btn btn-primary', href: '/' }, 'Back to the lobby') })));
  setMeta({ title: 'Page not found', noindex: true });
}
