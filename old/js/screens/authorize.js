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
import { infoTip } from '../ui/tooltip.js';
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

  const shell = (...body) => h('section', { class: 'auth-card', 'aria-labelledby': 'auth-title' }, h('header', { class: 'auth-head' }, brandMark(), h('span', null, roomName())), ...body);

  function fail(title, text) {
    render(page, shell(emptyState({ iconName: 'agent', title, text, action: button({ label: t('auth.goLobby'), icon: 'cash', variant: 'secondary', collapse: false, href: '/' }) })));
  }

  if (failure || !requestId) {
    const code = FAILURES.has(failure) ? failure : 'none';
    fail(t(`auth.fail.${code}.title`), route.params.get('error_description') ?? t(`auth.fail.${code}.text`));
    return { destroy() {} };
  }

  if (document.documentElement.hasAttribute('data-club')) {
    const permissions = (items, group) => h('ul', { class: group, 'aria-hidden': 'true' },
      items.map((_, i) => h('li', null, sk('circle'), sk('line', i % 2 ? 'w-80' : 'w-60'))));
    render(page, shell(skeleton(t('auth.loading'), [
      h('div', { class: 'auth-client' }, sk('circle'), h('div', null, sk('line', 'lg w-50'), sk('line', 'w-80'), sk('line', 'w-60'))),
      session.signedIn ? h('div', { class: 'auth-player' }, sk('circle'), h('span', null, sk('line', 'w-30'), sk('line', 'w-50'))) : null,
      h('div', { class: 'auth-scope' }, permissions(CAN, 'auth-can'), permissions(CANNOT, 'auth-cannot')),
      session.signedIn ? h('div', { class: 'auth-actions' }, sk('btn', 'lg'), sk('btn', 'lg')) :
        [h('div', { class: 'join join-card' }, sk('line', 'lg w-60'), sk('line'), sk('btn'), sk('btn', 'lg')), sk('btn')],
    ], 'sk-auth')));
  } else {
    render(page, shell(skeleton(t('auth.loading'), [h('div', { class: 'sk-row' }, sk('circle', 'lg'), h('div', { class: 'sk-stack' }, sk('line', 'lg w-60'), sk('line', 'w-40'))), sk('box'), sk('btn', 'lg')])));
  }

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
        h('h1', { id: 'auth-title' }, c.name, infoTip({ text: t('auth.info'), label: t('auth.infoLabel') })),
        h('p', { class: 'auth-wants' }, t('auth.wants', { room: roomName() })),
        // A verified app is one whose identity is its own https address (a
        // client ID metadata document): name that domain, then where it returns.
        c.verified ? h('p', { class: 'auth-return is-verified' }, icon('shield'), h('span', null, t('auth.verified', { host: hostOf(c.id) }))) : null,
        h('p', { class: 'auth-return' }, icon('external'), h('span', null, t('auth.returns', { host: request.redirect_host }))),
      ),
    );
  }

  function scope() {
    return h(
      'div',
      { class: 'auth-scope' },
      h('ul', { class: 'auth-can', 'aria-label': t('auth.canLabel') }, CAN.map((key) => h('li', null, icon('check'), h('span', null, t(key))))),
      h('ul', { class: 'auth-cannot', 'aria-label': t('auth.cannotLabel') }, CANNOT.map((key) => h('li', null, icon('close'), h('span', null, t(key))))),
    );
  }

  let msg = null; // the message slot under the buttons

  /** Allow or deny; the API says where to go next, and the page goes there. */
  function decide(button, allow) {
    if (leaving) return;
    const other = button.parentElement.querySelector(allow ? '.auth-deny' : '.auth-allow');
    button.disabled = other.disabled = true;
    button.classList.add('is-busy');
    api
      .post(`/v1/oauth/requests/${encodeURIComponent(requestId)}/${allow ? 'approve' : 'deny'}`, {}, allow ? undefined : { auth: false })
      .then(({ redirect_to: target }) => {
        leaving = true;
        render(page, shell(h('div', { class: 'auth-done', role: 'status' }, h('span', { class: 'spinner' }), h('p', null, t(allow ? 'auth.connected' : 'auth.cancelled', { host: request.redirect_host })))));
        location.assign(target);
      })
      .catch((error) => {
        button.disabled = other.disabled = false;
        button.classList.remove('is-busy');
        if (error.status === 404) return fail(t('auth.expired.title'), t('auth.expired.text'));
        msg?.error(errorText(error));
      });
  }

  function paint() {
    if (!request || leaving) return;
    if (!session.signedIn) {
      render(
        page,
        shell(
          client(),
          scope(),
          joinPanel({ title: t('auth.firstPlayer'), intro: t('auth.firstPlayerInfo'), onReady: paint }),
          button({ label: t('common.cancel'), icon: 'close', variant: 'ghost', block: true, collapse: false, class: 'auth-deny', onclick: (event) => decide(event.currentTarget, false) }),
        ),
      );
      return;
    }
    msg = messageSlot();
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
    allow.focus({ preventScroll: true });
  }

  const off = sessionChanged.on(paint);
  return {
    destroy() {
      alive = false;
      off();
    },
  };
}
