import assert from 'node:assert/strict';
import test from 'node:test';

// Minimal DOM fixture for the real screen and shared controls. It does not
// implement layout; these tests check state and that controls stay mounted.
class Node extends EventTarget {
  children = [];
  attrs = new Map();
  dataset = {};
  style = { setProperty() {} };
  value = '';
  checked = false;
  hidden = false;
  disabled = false;
  classList = {
    contains: (name) => (this.getAttribute('class') ?? '').split(/\s+/).includes(name),
    toggle: (name, on) => {
      const names = new Set((this.getAttribute('class') ?? '').split(/\s+/).filter(Boolean));
      (on ?? !names.has(name)) ? names.add(name) : names.delete(name);
      this.setAttribute('class', [...names].join(' '));
    },
    add: (name) => this.classList.toggle(name, true),
    remove: (name) => this.classList.toggle(name, false),
  };

  constructor(tag) { super(); this.tag = tag; }
  get firstChild() { return this.children[0]; }
  append(...children) { this.children.push(...children); }
  replaceChildren(...children) { this.children = children; }
  setAttribute(key, value) { this.attrs.set(key, value); }
  hasAttribute(key) { return this.attrs.has(key); }
  getAttribute(key) { return this.attrs.get(key) ?? null; }
  toggleAttribute(key, on) { on ? this.attrs.set(key, '') : this.attrs.delete(key); }
  closest() { return null; }
  focus() { document.activeElement = this; }
  click() { if (!this.disabled) this.dispatchEvent(new Event('click')); }
  querySelector(selector) { return this.querySelectorAll(selector)[0]; }
  querySelectorAll(selector) {
    const attr = selector.match(/^\[([\w-]+)="([^"]+)"\]$/);
    const matches = (node) => attr ? node.getAttribute(attr[1]) === attr[2]
      : selector[0] === '.' ? node.classList.contains(selector.slice(1)) : node.tag === selector;
    return this.children.flatMap((node) => node instanceof Node ? [...(matches(node) ? [node] : []), ...node.querySelectorAll(selector)] : []);
  }
  get textContent() { return this.children.map((child) => child instanceof Node ? child.textContent : child).join(''); }
  set textContent(value) { this.replaceChildren(value); }
}

const storage = new Map([['nlh.session', JSON.stringify({ token: 'test-member', id: 'member' })]]);
const toasts = new Node('div');
globalThis.Node = Node;
globalThis.window = new EventTarget();
globalThis.history = {};
globalThis.location = new URL('https://room.test/cashier/balances');
globalThis.localStorage = { getItem: (key) => storage.get(key) ?? null, setItem: (key, value) => storage.set(key, value) };
globalThis.document = Object.assign(new EventTarget(), {
  documentElement: new Node('html'),
  createElement: (tag) => new Node(tag),
  createElementNS: (_, tag) => new Node(tag),
  getElementById: () => toasts,
});
globalThis.ResizeObserver = class { observe() {} };
const { mountCashier } = await import('../js/screens/cashier.js');
const { playMoney, setPlayMoney } = await import('../js/core/mode.js');
const { account, loadAssets } = await import('../js/core/store.js');
const { t } = await import('../js/core/i18n.js');

const real = { id: 'usdc', symbol: 'USDC', kind: 'token', chain_id: 1, chain: 'Ethereum', unit: 1, decimals: 0 };
const other = { ...real, id: 'eth', symbol: 'ETH', chain_id: 10, chain: 'Optimism' };
const play = { id: 'play', symbol: 'PLAY', kind: 'play' };
const destination = `0x${'a'.repeat(40)}`;
const route = (tab, params) => ({ name: 'cashier', tab, params: new URLSearchParams(params) });

test('Balances switches the lobby mode, summary and rows in place', async (ctx) => {
  let assets = [real, other, play];
  ctx.mock.method(globalThis, 'fetch', async () => Response.json(assets));
  setPlayMoney(false);
  await loadAssets();
  account.value = { me: { balances: { usdc: 100 }, games: { tables: [{ asset: 'play' }] } } };
  const root = new Node('div');
  const screen = mountCashier(root, route('balances'));
  ctx.after(() => screen.destroy());
  const mode = root.querySelector('.practice');
  const row = () => root.querySelector('.bal-name')?.querySelector('strong').textContent;
  const inPlay = () => root.querySelectorAll('.stat')[1].querySelector('strong').textContent;
  assert.equal(mode.textContent, t('network.play'));
  assert.equal(mode.getAttribute('aria-pressed'), 'false');
  assert.equal(row(), 'USDC');
  assert.equal(inPlay(), '0');

  root.querySelectorAll('.chip')[1].click();
  assert.equal(root.querySelector('[aria-checked="true"]').textContent, 'Ethereum');
  assert.equal(root.querySelectorAll('.bal-row').length, 1);
  const search = root.querySelector('input');
  search.value = 'usdc';
  search.dispatchEvent(new Event('input'));
  mode.focus();
  mode.click();
  assert.equal(mode, root.querySelector('.practice'));
  assert.equal(document.activeElement, mode);
  assert.equal(search.value, '');
  assert.equal(playMoney(), true);
  assert.equal(storage.get('nlh.playMoney.member'), 'true');
  assert.equal(mode.getAttribute('aria-pressed'), 'true');
  assert.equal(row(), 'PLAY');
  assert.equal(inPlay(), '1');
  assert.equal(root.querySelector('.bal-actions').children.length, 0);

  mode.click();
  assert.equal(root.querySelectorAll('.bal-row').length, 2);
  mode.click();
  screen.update(route('balances'));
  assert.equal(root.querySelector('.practice').getAttribute('aria-pressed'), 'true');
  assets = [real];
  await loadAssets();
  assert.equal(root.querySelector('.practice').hidden, true);
  assert.equal(row(), 'USDC');
});

test('withdrawal Save stays in its slot and becomes disabled again after saving automation', async (ctx) => {
  ctx.mock.timers.enable({ apis: ['setTimeout'] });
  const requests = [];
  ctx.mock.method(globalThis, 'fetch', async (url, { method, body }) => {
    const { pathname } = new URL(url);
    if (pathname === '/v1/assets') return Response.json([real, play]);
    requests.push([pathname, method, JSON.parse(body)]);
    return Response.json({});
  });
  await loadAssets();
  document.documentElement.setAttribute('data-club', '');
  account.value = null;
  const root = new Node('div');
  const screen = mountCashier(root, route('withdraw', { asset: 'play' }));
  ctx.after(() => screen.destroy());
  assert.equal(root.querySelector('.payout-actions').children.length, 2);
  assert.equal(root.querySelectorAll('.wd-feedback').length, 2);
  account.value = { me: { balances: { usdc: 100 }, payout_address: destination, auto_withdraw: false } };
  account.changed.emit(account.value);
  assert.match(root.querySelector('.cb-current').textContent, /USDC/);
  const actions = root.querySelector('.payout-actions');
  const [save] = actions.children;
  const [, auto] = root.querySelector('.payout-checks').querySelectorAll('input');
  assert.equal(save.hidden, false);
  assert.equal(save.disabled, true);
  auto.checked = true;
  auto.dispatchEvent(new Event('change'));
  assert.equal(save, actions.firstChild);
  assert.equal(save.hidden, false);
  assert.equal(save.disabled, false);
  save.click();
  await new Promise(setImmediate);
  assert.deepEqual(requests, [['/v1/me/payout', 'PUT', { address: destination, auto_withdraw: true }]]);
  assert.equal(save.disabled, true);
  assert.equal(save.hidden, false);
});
