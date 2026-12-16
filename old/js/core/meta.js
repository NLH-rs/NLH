// The document's title, description and canonical link, per route. Built
// with DOM APIs only. Screens call `setMeta` once they know what they show
// (a table's name or a player's name). app.js sets the route's default first.

import { absolute } from './router.js';
import { t } from './i18n.js';
import { room } from './room.js';

let current = { title: null, description: null, path: null, noindex: false };

function tag(selector, create) {
  let el = document.head.querySelector(selector);
  if (!el) {
    el = create();
    document.head.append(el);
  }
  return el;
}

function paint() {
  const { title, description, path, noindex } = current;
  document.title = title ? `${title} | ${room.name}` : room.tagline ? `${room.name} | ${room.tagline}` : room.name;
  tag('meta[name="description"]', () => Object.assign(document.createElement('meta'), { name: 'description' })).setAttribute('content', description || room.description || t('meta.default'));
  for (const field of ['title', 'description']) {
    const value = field === 'title' ? document.title : document.querySelector('meta[name="description"]').content;
    for (const meta of document.querySelectorAll(`meta[property="og:${field}"],meta[name="twitter:${field}"]`)) meta.content = value;
  }
  const canonical = tag('link[rel="canonical"]', () => Object.assign(document.createElement('link'), { rel: 'canonical' }));
  if (path) canonical.setAttribute('href', absolute(path));
  else canonical.removeAttribute('href');
  const robots = document.head.querySelector('meta[name="robots"]');
  if (noindex) tag('meta[name="robots"]', () => Object.assign(document.createElement('meta'), { name: 'robots' })).setAttribute('content', 'noindex');
  else robots?.remove();
}

/** Accepts a canonical path without a query. `noindex` marks private or missing pages. */
export function setMeta({ title = null, description = null, path = null, noindex = false } = {}) {
  current = { title, description, path, noindex };
  paint();
}

/** Repaints with the current values (the room's name changed). */
export const refreshMeta = paint;
