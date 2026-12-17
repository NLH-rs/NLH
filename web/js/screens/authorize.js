// Connecting an AI agent with OAuth: the page an MCP client (Claude, Cursor,
// VS Code...) opens in the browser. The API's `GET /authorize` checked the
// client's request and sent the person here with its id; this page shows who
// is asking and what the agent may do, lets a visitor create their player (or
// sign in with their key) on the spot, and then allows or denies. Either way
// the API answers with the address to return to, and the page goes there.
//
//   /authorize?request=<id>    a pending request
//   /authorize?error=<code>    a request the API refused before it could
//                              return to the client (unknown client, bad
//                              redirect address)

import * as api from '../core/api.js';
import { h, render } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { setMeta } from '../core/meta.js';
import { session, sessionChanged } from '../core/session.js';
import { brandMark, roomName } from '../ui/brand.js';
import { button } from '../ui/button.js';
import { avatar, emptyState, errorText, messageSlot, sk, skeleton } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { joinPanel } from '../ui/join.js';

/** What a connected agent may and may not do: the agent key's scope (`auth.can.<n>`, `auth.cannot.<n>`). */
const CAN = ['auth.can.play', 'auth.can.tournaments'];
const CANNOT = ['auth.cannot.withdraw', 'auth.cannot.key'];

/** The API's refusals before it could return to the client: `auth.fail.<code>.title` and `.text`. */
const FAILURES = new Set(['invalid_client', 'invalid_redirect_uri', 'invalid_request']);

/** The host of a URL, or the text itself when it is not one. */
function hostOf(url) {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

export function mountAuthorize(root, route) {
  const requestId = route.params.get('request');
  const failure = route.params.get('error');
  const page = h('div', { class: 'page auth-page' });
  render(root, page);
  setMeta({ title: t('title.authorize'), noindex: true });

  let request = null; // the pending request, once loaded
  let alive = true;
  let leaving = false; // allowed or denied: on the way back to the app

  const shell = (...body) => h('section', { class: 'auth-card', 'aria-labelledby': 'auth-title' },
    h('header', { class: 'auth-head' }, brandMark(), h('h1', { id: 'auth-title' }, t('title.authorize'))), ...body);

  function fail(title, text) {
    request = null;
    render(page, shell(emptyState({ iconName: 'agent', title, text, action: button({ label: t('auth.goLobby'), icon: 'cash', variant: 'secondary', collapse: false, href: '/' }) })));
  }

  if (failure || !requestId) {
    const code = FAILURES.has(failure) ? failure : 'none';
    fail(t(`auth.fail.${code}.title`), t(`auth.fail.${code}.text`));
    return { destroy() {} };
  }

  const permissions = (items, group) => h('ul', { class: group, 'aria-hidden': 'true' },
    items.map((_, i) => h('li', null, sk('circle'), sk('line', i % 2 ? 'w-80' : 'w-60'))));
  render(page, shell(skeleton(t('auth.loading'), [
    h('div', { class: 'auth-client' }, sk('circle'), h('div', null, sk('line', 'lg w-50'), sk('line', 'w-80'), sk('line', 'w-60'))),
    session.signedIn ? h('div', { class: 'auth-player' }, sk('circle'), h('span', null, sk('line', 'w-30'), sk('line', 'w-50'))) : null,
    h('div', { class: 'auth-scope' }, permissions(CAN, 'auth-can'), permissions(CANNOT, 'auth-cannot')),
    session.signedIn ? h('div', { class: 'auth-actions' }, sk('btn', 'lg'), sk('btn', 'lg')) :
      [h('div', { class: 'join join-card' }, sk('line', 'lg w-60'), sk('line'), sk('btn'), sk('btn', 'lg')), sk('btn')],
  ], 'sk-auth')));

  api.get(`/v1/oauth/requests/${encodeURIComponent(requestId)}`, { auth: false }).then(
    (value) => {
      if (!alive) return;
      request = value;
      paint();
    },
    (error) => {
      if (!alive) return;
      if (error.status === 404) fail(t('auth.expired.title'), t('auth.expired.text'));
      else fail(t('auth.loadFailed'), errorText(error));
    },
  );

  /** The app asking: its name, where it sends you back, and whether its identity is verified. */
  function client() {
    const c = request.client;
    return h(
      'div',
      { class: 'auth-client' },
      avatar(c.name, c.id),
      h(
        'div',
        null,
        h('h2', null, h('bdi', null, c.name)),
        h('p', { class: 'auth-wants' }, t('auth.wants', { room: roomName() })),
        // A verified app is one whose identity is its own https address (a
        // client ID metadata document): name that domain, then where it returns.
        c.verified ? h('p', { class: 'auth-return is-verified' }, icon('shield'), h('span', null, t('auth.verified', { host: hostOf(c.id) }))) : null,
        h('p', { class: 'auth-return' }, icon('external'), h('span', null, t('auth.returns', { host: `\u2068${request.redirect_host}\u2069` }))),
      ),
    );
  }

  function scope() {
    const group = (kind, keys, mark) => h('section', { class: `auth-${kind}` },
      h('h3', null, t(`auth.${kind}Label`)),
      h('ul', null, keys.map((key) => h('li', null, icon(mark), h('span', null, t(key))))));
    return h(
      'div',
      { class: 'auth-scope' },
      group('can', CAN, 'check'), group('cannot', CANNOT, 'close'),
      h('aside', { class: 'auth-info', 'aria-label': t('auth.infoLabel') }, icon('agent'), t('auth.info')),
    );
  }

  const msg = messageSlot();
  let pending = false;

  /** Allow or deny; the API says where to go next, and the page goes there. */
  function decide(button, allow) {
    if (!alive || pending || leaving || !request) return;
    pending = true;
    msg.clear();
    const signedIn = session.signedIn;
    const player = session.id;
    const card = button.closest('.auth-card');
    card.inert = true;
    card.setAttribute('aria-busy', 'true');
    button.classList.add('is-busy');
    api
      .post(`/v1/oauth/requests/${encodeURIComponent(requestId)}/${allow ? 'approve' : 'deny'}`, {}, allow ? undefined : { auth: false })
      .then(({ redirect_to: target }) => {
        if (!alive) return;
        leaving = true;
        render(page, shell(h('div', { class: 'auth-done', role: 'status' }, h('span', { class: 'spinner' }), h('p', null, t(allow ? 'auth.connected' : 'auth.cancelled', { host: request.redirect_host })))));
        location.assign(target);
      })
      .catch((error) => {
        if (!alive) return;
        pending = false;
        card.inert = false;
        card.removeAttribute('aria-busy');
        button.classList.remove('is-busy');
        if (error.status === 404) return fail(t('auth.expired.title'), t('auth.expired.text'));
        if (signedIn !== session.signedIn || player !== session.id) paint();
        else button.focus({ preventScroll: true });
        msg.error(errorText(error));
      });
  }

  function paint() {
    if (!alive || !request || pending || leaving) return;
    if (!session.signedIn) {
      render(
        page,
        shell(
          client(),
          scope(),
          joinPanel({ title: t('auth.firstPlayer'), intro: t('auth.firstPlayerInfo'), onReady: paint }),
          button({ label: t('common.cancel'), icon: 'close', variant: 'ghost', block: true, collapse: false, class: 'auth-deny', onclick: (event) => decide(event.currentTarget, false) }),
          msg.el,
        ),
      );
      return;
    }
    const deny = button({ label: t('auth.deny'), icon: 'close', variant: 'secondary', size: 'lg', collapse: false, class: 'auth-deny', onclick: () => decide(deny, false) });
    const allow = button({ label: t('auth.allow'), icon: 'check', variant: 'primary', size: 'lg', class: 'auth-allow', onclick: () => decide(allow, true) });
    render(
      page,
      shell(
        client(),
        h('div', { class: 'auth-player' }, avatar(session.name, session.id), h('span', null, h('small', null, t('auth.playingAs')), h('strong', null, session.name))),
        scope(),
        h('div', { class: 'auth-actions' }, deny, allow),
        msg.el,
      ),
    );
  }

  const off = sessionChanged.on(paint);
  return {
    destroy() {
      alive = false;
      off();
    },
  };
}
