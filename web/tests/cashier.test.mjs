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
  get id() { return this.getAttribute('id') ?? ''; }
  set id(value) { this.setAttribute('id', value); }
  append(...children) {
    for (const child of children) {
      if (child instanceof Node) child.parentNode = this;
      this.children.push(child);
    }
  }
  replaceChildren(...children) {
    for (const child of this.children) if (child instanceof Node) child.parentNode = null;
    this.children = [];
    this.append(...children);
  }
  contains(node) { return node === this || this.children.some((child) => child instanceof Node && child.contains(node)); }
  remove() {
    if (!this.parentNode) return;
    this.parentNode.children = this.parentNode.children.filter((child) => child !== this);
    this.parentNode = null;
  }
  replaceWith(next) {
    next.parentNode = this.parentNode;
    this.parentNode.children[this.parentNode.children.indexOf(this)] = next;
    this.parentNode = null;
  }
  showModal() { this.open = true; }
  close() {
    if (!this.open) return;
    this.open = false;
    this.dispatchEvent(new Event('close'));
  }
  setAttribute(key, value) { this.attrs.set(key, value); }
  hasAttribute(key) { return this.attrs.has(key); }
  getAttribute(key) { return this.attrs.get(key) ?? null; }
  removeAttribute(key) { this.attrs.delete(key); }
  toggleAttribute(key, on) { on ? this.attrs.set(key, '') : this.attrs.delete(key); }
  closest() { return null; }
  focus() { document.activeElement = this; }
  click() { if (!this.disabled) this.dispatchEvent(new Event('click')); }
  querySelector(selector) { return this.querySelectorAll(selector)[0]; }
  querySelectorAll(selector) {
    if (selector === ':scope > svg.icon') return this.children.filter((n) => n.tag === 'svg' && n.classList.contains('icon'));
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
  body: new Node('body'),
  documentElement: new Node('html'),
  createElement: (tag) => new Node(tag),
  createElementNS: (_, tag) => new Node(tag),
  getElementById: () => toasts,
});
globalThis.ResizeObserver = class { observe() {} };
const { mountCashier, openDeposit, waitingText, withdrawLimits } = await import('../js/screens/cashier.js');
const { playMoney, setPlayMoney } = await import('../js/core/mode.js');
const { parse, routeChanged } = await import('../js/core/router.js');
const { session } = await import('../js/core/session.js');
const { account, loadAssets } = await import('../js/core/store.js');
const { t } = await import('../js/core/i18n.js');
const { depositArrived } = await import('../js/core/deposit-watch.js');

const real = { id: 'usdc', symbol: 'USDC', kind: 'token', chain_id: 1, chain: 'Ethereum', unit: 1, decimals: 0 };
const other = { ...real, id: 'eth', symbol: 'ETH', chain_id: 10, chain: 'Optimism' };
const play = { id: 'play', symbol: 'PLAY', kind: 'play' };
const destination = `0x${'a'.repeat(40)}`;
const route = (tab, params) => ({ name: 'cashier', tab, params: new URLSearchParams(params) });
const tick = () => new Promise(setImmediate);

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

test('withdrawal payout actions keep their slots through loading, saving and forgetting', async (ctx) => {
  ctx.mock.timers.enable({ apis: ['setTimeout'] });
  const requests = [];
  ctx.mock.method(globalThis, 'fetch', async (url, { method, body }) => {
    const { pathname } = new URL(url);
    if (pathname === '/v1/assets') return Response.json([real, play]);
    requests.push([pathname, method, JSON.parse(body)]);
    return Response.json({});
  });
  await loadAssets();
  account.value = null;
  const root = new Node('div');
  const screen = mountCashier(root, route('withdraw', { asset: 'play' }));
  ctx.after(() => screen.destroy());
  assert.equal(root.querySelector('.payout-actions').children.length, 2);
  assert.equal(root.querySelectorAll('.wd-feedback').length, 2);
  assert.equal(root.querySelector('.wd-fields').children.length, 2);
  account.value = { me: { balances: { usdc: 100 }, payout_address: destination, auto_withdraw: false } };
  account.changed.emit(account.value);
  assert.match(root.querySelector('.cb-current').textContent, /USDC/);
  const actions = root.querySelector('.payout-actions');
  const [save, clear] = actions.children;
  const [remember, auto] = root.querySelector('.payout-checks').querySelectorAll('input');
  assert.equal(save.hidden, false);
  assert.equal(save.disabled, true);
  assert.equal(clear.disabled, false);
  assert.equal(save.getAttribute('type'), 'button');
  assert.equal(clear.getAttribute('type'), 'button');
  auto.checked = true;
  auto.dispatchEvent(new Event('change'));
  assert.equal(save, actions.firstChild);
  assert.equal(save.hidden, false);
  assert.equal(save.disabled, false);
  save.click();
  await tick();
  assert.deepEqual(requests, [['/v1/me/payout', 'PUT', { address: destination, auto_withdraw: true }]]);
  assert.equal(save.disabled, true);
  assert.equal(save.hidden, false);

  const address = root.querySelector('.wd-address').querySelector('input');
  address.value = 'invalid';
  address.dispatchEvent(new Event('input'));
  assert.equal(clear.disabled, true);
  assert.equal(auto.checked, false);
  remember.checked = true;
  remember.dispatchEvent(new Event('change'));
  save.click();
  assert.equal(address.getAttribute('aria-invalid'), 'true');
  assert.equal(document.activeElement, address);
  assert.equal(requests.length, 1);
  address.value = destination;
  address.dispatchEvent(new Event('input'));
  assert.equal(address.getAttribute('aria-invalid'), 'false');

  clear.click();
  assert.equal(clear.querySelector('.btn-label').textContent, t('payout.confirmForget'));
  assert.equal(requests.length, 1);
  clear.click();
  await tick();
  assert.deepEqual(requests[1], ['/v1/me/payout', 'PUT', { address: null, auto_withdraw: false }]);
  assert.equal(root.querySelector('.payout-actions'), actions);
  assert.deepEqual(actions.children, [save, clear]);
  assert.equal(clear.disabled, true);
  assert.equal(clear.hidden, false);
  assert.equal(auto.disabled, true);
  assert.equal(auto.checked, false);
});

test('withdrawal limits follow the locked part of the balance', () => {
  const me = { balances: { usdc: 100, eth: 5 }, withdrawable: { usdc: 40 }, locked: { usdc: 60 } };
  assert.deepEqual(withdrawLimits(me, 'usdc'), { balance: 100, withdrawable: 40, locked: 60 });
  // A server without the fields, or an asset it does not report, allows the whole balance.
  assert.deepEqual(withdrawLimits(me, 'eth'), { balance: 5, withdrawable: 5, locked: 0 });
  assert.deepEqual(withdrawLimits({ balances: { usdc: 7 } }, 'usdc'), { balance: 7, withdrawable: 7, locked: 0 });
  assert.deepEqual(withdrawLimits(null, 'usdc'), { balance: 0, withdrawable: 0, locked: 0 });
  // Neither number can exceed what the account holds (chips left at a table, for example).
  assert.deepEqual(withdrawLimits({ balances: { usdc: 30 }, withdrawable: { usdc: 50 }, locked: { usdc: 90 } }, 'usdc'), { balance: 30, withdrawable: 30, locked: 30 });
});

test('a pending withdrawal says when it will be sent until that time has passed', () => {
  const now = Date.now();
  const pending = { status: 'pending', available_at: now + 600_000 };
  assert.match(waitingText(pending, now).textContent, new RegExp(t('cashier.sendsAt', { when: '' }).trim()));
  assert.equal(waitingText({ ...pending, available_at: now - 1 }, now), null);
  assert.equal(waitingText({ ...pending, status: 'broadcast' }, now), null);
  assert.equal(waitingText({ status: 'pending' }, now), null, 'older records have no time');
});

test('the withdraw form caps the amount at what is unlocked and explains the rest', async (ctx) => {
  ctx.mock.method(globalThis, 'fetch', async () => Response.json([real, play]));
  await loadAssets();
  account.value = { me: { balances: { usdc: 100 }, withdrawable: { usdc: 40 }, locked: { usdc: 60 } } };
  const root = new Node('div');
  const screen = mountCashier(root, route('withdraw', { asset: 'usdc' }));
  ctx.after(() => screen.destroy());
  assert.match(root.querySelector('.wd-note').textContent, new RegExp(t('cashier.lockedNote', { amount: '60 USDC' })));

  const input = root.querySelector('.token-field');
  const submit = root.querySelector('[type="submit"]');
  const type = (value) => { input.value = value; input.dispatchEvent(new Event('input')); };
  type('50');
  assert.equal(submit.disabled, true);
  assert.match(root.textContent, new RegExp(t('cashier.lockedMax', { amount: '40 USDC' })));
  type('40');
  assert.doesNotMatch(root.textContent, new RegExp(t('cashier.lockedMax', { amount: '40 USDC' })));
  type('');
  root.querySelector('.wd-field').children[1].click();
  assert.equal(input.value, '40', 'Max stops at the withdrawable amount');

  // Playing unlocks more: the note and the limit follow the account.
  account.value = { me: { balances: { usdc: 100 }, withdrawable: { usdc: 100 }, locked: { usdc: 0 } } };
  account.changed.emit(account.value);
  assert.equal(root.querySelector('.wd-note'), undefined);
  type('100');
  assert.doesNotMatch(root.textContent, new RegExp(t('cashier.lockedMax', { amount: '' }).trim()));
});

test('cashier tabs keep a labelled panel and handle guest and play-only routes', async (ctx) => {
  ctx.mock.method(globalThis, 'fetch', async (url) => {
    assert.equal(new URL(url).pathname, '/v1/assets');
    return Response.json([play]);
  });
  await loadAssets();
  account.value = { me: { balances: {} } };
  session.signOut();
  ctx.after(() => session.adopt({ token: 'test-member', id: 'member' }));
  const root = new Node('div');
  const screen = mountCashier(root, parse(new URL('/cashier', location)));
  ctx.after(() => screen.destroy());
  const panel = root.querySelector('[role="tabpanel"]');
  assert.equal(panel.getAttribute('aria-labelledby'), 'cashier-tab-balances');
  root.querySelector('[aria-selected="true"]').focus();
  for (const tab of ['deposit', 'withdraw', 'history']) {
    screen.update(route(tab));
    const selected = root.querySelector('[aria-selected="true"]');
    assert.equal(selected.id, `cashier-tab-${tab}`);
    assert.equal(selected.getAttribute('aria-controls'), panel.id);
    assert.equal(panel.getAttribute('aria-labelledby'), selected.id);
    assert.equal(document.activeElement, selected);
    assert.ok(panel.querySelector('.join'));
  }

  const dialogOpen = () => document.body.querySelector('dialog');
  openDeposit();
  assert.ok(dialogOpen().querySelector('.join'));
  dialogOpen().close();
  assert.equal(dialogOpen(), undefined);

  session.adopt({ token: 'test-member', id: 'member' });
  assert.equal(panel.querySelector('h2').textContent, t('cashier.tab.history'));
  assert.equal(panel.querySelector('.empty').textContent, t('cashier.noTransactions'));
  for (const [tab, key] of [['deposit', 'playOnlyDeposit'], ['withdraw', 'playOnlyWithdraw']]) {
    screen.update(route(tab));
    assert.equal(panel.querySelector('h2').textContent, t(`cashier.tab.${tab}`));
    assert.equal(panel.querySelector('.empty').textContent, t(`cashier.${key}`));
  }
});

test('deposit retries in the same sheet and keeps targeted routes and dialogs on the requested network', async (ctx) => {
  const info = { address: destination, chains: [
    { chain_id: 1, name: 'Ethereum', assets: [real.id] },
    { chain_id: 10, name: 'Optimism', assets: [other.id] },
  ] };
  let attempts = 0;
  let resolveLast;
  ctx.mock.method(globalThis, 'fetch', async (url) => {
    const { pathname } = new URL(url);
    if (pathname === '/v1/assets') return Response.json([real, other, play]);
    assert.equal(pathname, '/v1/deposit-address');
    if (++attempts === 1) return Response.json({ message: 'Please retry' }, { status: 503 });
    if (attempts === 5) return new Promise((resolve) => { resolveLast = resolve; });
    return Response.json(info);
  });
  await loadAssets();
  account.value = null;
  const root = new Node('div');
  const screen = mountCashier(root, route('deposit', { asset: other.id, chips: '20' }));
  ctx.after(() => screen.destroy());
  assert.equal(root.querySelector('.deposit-need').querySelectorAll('.sk-line').length, 2);
  assert.equal(attempts, 0);
  account.value = { me: { balances: {} } };
  account.changed.emit(account.value);
  const heading = root.querySelector('h2');
  assert.equal(root.querySelector('.deposit-content').getAttribute('aria-busy'), 'true');
  await tick();
  assert.equal(root.querySelector('.empty').querySelector('p').textContent, 'Please retry');
  root.querySelector('.empty').querySelector('button').click();
  assert.equal(root.querySelector('.deposit-content').getAttribute('aria-busy'), 'true');
  await tick();
  assert.equal(root.querySelector('h2'), heading);
  assert.equal(root.querySelector('.address').textContent, destination);
  assert.equal(root.querySelector('.deposit-need').querySelector('p').textContent,
    t('cashier.sendAsset', { asset: 'ETH', chain: 'Optimism' }) + t('cashier.depositNeeded', { amount: '20 ETH' }));
  assert.equal(root.querySelector('.chips'), undefined);
  assert.equal(root.querySelector('.deposit-chains'), undefined);

  screen.update(route('deposit', { asset: 'not-listed' }));
  await tick();
  assert.equal(root.querySelector('.empty').textContent, t('cashier.depositUnavailable'));
  assert.equal(root.querySelector('.address'), undefined);

  openDeposit(real.id, 7);
  const dialog = document.body.querySelector('dialog');
  assert.equal(dialog.querySelectorAll('h2').length, 1);
  assert.equal(dialog.querySelector('.deposit-content').getAttribute('aria-busy'), 'true');
  await tick();
  assert.match(dialog.querySelector('.deposit-need').textContent, /USDC.*Ethereum.*7 USDC/);
  assert.equal(dialog.querySelector('.deposit-chains'), undefined);
  dialog.querySelector(`[aria-label="${t('cashier.closeDeposit')}"]`).click();
  assert.equal(document.body.querySelector('dialog'), undefined);

  openDeposit(other.id);
  const loading = document.body.querySelector('dialog');
  routeChanged.emit(route('history'));
  resolveLast(Response.json(info));
  await tick();
  assert.equal(document.body.querySelector('dialog'), undefined);
  assert.equal(loading.querySelector('.address'), undefined);
});

test('generic deposit switches networks in place and copies the full address with local feedback', async (ctx) => {
  const info = { address: destination, chains: [
    { chain_id: 1, name: 'Ethereum', assets: [real.id, other.id] },
    { chain_id: 2, name: 'Unsupported', assets: [play.id] },
    { chain_id: 10, name: 'Optimism', assets: [other.id] },
  ] };
  ctx.mock.method(globalThis, 'fetch', async (url) => Response.json(new URL(url).pathname === '/v1/assets' ? [real, other, play] : info));
  await loadAssets();
  openDeposit();
  const dialog = document.body.querySelector('dialog');
  ctx.after(() => dialog.close());
  await tick();
  const picker = dialog.querySelector('.deposit-chains');
  assert.equal(picker.getAttribute('aria-label'), t('common.network'));
  assert.deepEqual(picker.children.map((option) => option.textContent), ['Ethereum', 'Optimism']);
  assert.equal(picker.children[0].getAttribute('aria-pressed'), 'true');
  assert.equal(dialog.querySelector('.accept-row').textContent, 'USDC');
  picker.children[1].focus();
  picker.children[1].click();
  assert.equal(document.activeElement, picker.children[1]);
  assert.equal(picker.children[0].getAttribute('aria-pressed'), 'false');
  assert.equal(picker.children[1].getAttribute('aria-pressed'), 'true');
  assert.equal(dialog.querySelector('.accept-row').textContent, 'ETH');
  assert.equal(dialog.querySelector('.qr').getAttribute('aria-label'), t('cashier.qr', { chain: 'Optimism' }));
  assert.match(dialog.querySelector('.deposit-title').textContent, /Optimism/);
  assert.equal(dialog.querySelector('.address').getAttribute('dir'), 'ltr');
  assert.equal(dialog.querySelector('.address').textContent, destination);

  const writes = [];
  const previous = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: {
    async writeText(value) {
      writes.push(value);
      if (writes.length === 1) throw new Error('denied');
    },
  } });
  ctx.after(() => {
    if (previous) Object.defineProperty(navigator, 'clipboard', previous);
    else delete navigator.clipboard;
  });
  ctx.mock.timers.enable({ apis: ['setTimeout'] });
  const copy = dialog.querySelector('.copy');
  copy.click();
  await tick();
  assert.equal(dialog.querySelector('.deposit-feedback').textContent, t('common.copyBlocked'));
  copy.click();
  await tick();
  assert.deepEqual(writes, [destination, destination]);
  assert.equal(dialog.querySelector('.deposit-feedback').textContent, '');
  assert.equal(copy.textContent, t('common.copied'));
  ctx.mock.timers.tick(2000);
  assert.equal(copy.textContent, t('cashier.copyAddress'));
});

test('an arriving deposit is confirmed in the open dialog, and "deposit more" returns to waiting', async (ctx) => {
  const info = { address: destination, chains: [{ chain_id: 1, name: 'Ethereum', assets: [real.id] }] };
  ctx.mock.method(globalThis, 'fetch', async (url) => Response.json(new URL(url).pathname === '/v1/assets' ? [real, other, play] : info));
  await loadAssets();
  openDeposit();
  const dialog = document.body.querySelector('dialog');
  ctx.after(() => dialog.close());
  await tick();
  const status = dialog.querySelector('.deposit-status');
  assert.equal(status.dataset.state, 'waiting');
  assert.match(status.textContent, new RegExp(t('cashier.depositListening')));
  depositArrived.emit([{ transfer: 'tx-1', asset: real.id, amount: '10000000', chips: 10, status: 'credited' }]);
  assert.equal(status.dataset.state, 'done');
  assert.match(status.textContent, new RegExp(t('cashier.depositReceived')));
  assert.match(status.textContent, /USDC/);
  const more = status.querySelectorAll('button').find((node) => node.textContent === t('cashier.depositMore'));
  more.click();
  assert.equal(status.dataset.state, 'waiting');
});

test('a targeted deposit opens the browser wallet with the exact shortfall', async (ctx) => {
  const asset = { ...other, kind: 'native', decimals: 2, unit: '10' };
  const from = `0x${'b'.repeat(40)}`;
  const calls = [];
  window.ethereum = { async request(request) {
    calls.push(request);
    return ({ eth_requestAccounts: [from], eth_chainId: '0xa', eth_sendTransaction: `0x${'c'.repeat(64)}` })[request.method];
  } };
  ctx.after(() => { delete window.ethereum; });
  ctx.mock.method(globalThis, 'fetch', async (url) => Response.json(new URL(url).pathname === '/v1/assets' ? [asset] : {
    address: destination, chains: [{ chain_id: 10, name: 'Optimism', assets: [asset.id] }],
  }));
  await loadAssets();
  openDeposit(asset.id, 7);
  const dialog = document.body.querySelector('dialog');
  ctx.after(() => dialog.close());
  await tick();
  assert.equal(calls.length, 0);
  const panel = dialog.querySelector('.deposit-wallet');
  assert.equal(panel.querySelector('input').value, '0.7');
  const form = panel.querySelector('form');
  assert.equal(form.hidden, false);
  form.dispatchEvent(new Event('submit', { cancelable: true }));
  await tick();
  assert.deepEqual(calls.find(({ method }) => method === 'eth_sendTransaction'), {
    method: 'eth_sendTransaction', params: [{ from, to: destination, chainId: '0xa', value: '0x46' }],
  });
  assert.equal(panel.querySelector('input').value, '');
  assert.equal(panel.querySelector('.deposit-wallet-status').textContent, t('cashier.walletSubmitted'));
});

test('the wallet block is absent without a wallet and recovers after a rejected request', async (ctx) => {
  const asset = { ...other, kind: 'native', decimals: 2, unit: '10' };
  ctx.mock.method(globalThis, 'fetch', async (url) => Response.json(new URL(url).pathname === '/v1/assets' ? [asset] : {
    address: destination, chains: [{ chain_id: 10, name: 'Optimism', assets: [asset.id] }],
  }));
  await loadAssets();
  delete window.ethereum;
  openDeposit(asset.id, 7);
  let dialog = document.body.querySelector('dialog');
  await tick();
  assert.equal(dialog.querySelector('.deposit-wallet').hidden, true);
  dialog.close();
  let reject = true;
  const provider = { async request({ method }) {
    if (method === 'eth_requestAccounts' && reject) throw Object.assign(new Error('no'), { code: 4001 });
    return ({ eth_requestAccounts: [`0x${'b'.repeat(40)}`], eth_chainId: '0xa', eth_sendTransaction: `0x${'c'.repeat(64)}` })[method];
  } };
  window.addEventListener('eip6963:requestProvider', () => window.dispatchEvent(new CustomEvent('eip6963:announceProvider', {
    detail: { provider, info: { uuid: 'w', name: 'Fox', icon: 'https://evil.example/x.png', rdns: 'io.fox' } },
  })), { once: true });
  openDeposit(asset.id, 7);
  dialog = document.body.querySelector('dialog');
  ctx.after(() => dialog.close());
  await tick();
  const panel = dialog.querySelector('.deposit-wallet');
  assert.equal(panel.hidden, false);
  assert.equal(panel.querySelector('img'), undefined);
  assert.ok(panel.querySelector('.wallet-glyph'));
  const submit = panel.querySelector('.btn-primary');
  panel.querySelector('form').dispatchEvent(new Event('submit', { cancelable: true }));
  await tick();
  assert.equal(panel.querySelector('.deposit-wallet-status').textContent, t('cashier.walletRejected'));
  assert.equal(submit.disabled, false);
  reject = false;
  panel.querySelector('form').dispatchEvent(new Event('submit', { cancelable: true }));
  await tick();
  assert.equal(panel.querySelector('.deposit-wallet-status').textContent, t('cashier.walletSubmitted'));
});

test('deposit never offers a QR or copy action for an invalid destination or a mismatched network', async (ctx) => {
  const info = { address: destination, chains: [{ chain_id: 10, name: 'Optimism', assets: [real.id] }] };
  ctx.mock.method(globalThis, 'fetch', async (url) => Response.json(new URL(url).pathname === '/v1/assets' ? [real] : info));
  await loadAssets();
  for (const address of [destination, '0x123', `0x${'0'.repeat(40)}`]) {
    info.address = address;
    openDeposit(real.id);
    const dialog = document.body.querySelector('dialog');
    await tick();
    assert.equal(dialog.querySelector('.empty').textContent, t('cashier.depositUnavailable'));
    assert.equal(dialog.querySelector('.qr'), undefined);
    assert.equal(dialog.querySelector('.copy'), undefined);
    dialog.close();
    info.chains[0].chain_id = 1;
  }
});

test('history renders transaction rows on direct load and on a same-screen route change', async (ctx) => {
  ctx.mock.method(globalThis, 'fetch', async () => Response.json([real, other]));
  await loadAssets();
  const historyRoute = parse(new URL('/cashier/history', location));
  const root = new Node('div');
  account.value = null;
  const screen = mountCashier(root, historyRoute);
  ctx.after(() => screen.destroy());
  assert.equal(root.querySelector('.cashier-ledger').getAttribute('aria-busy'), 'true');

  const at = Date.now();
  const withdrawal = { id: 'withdrawal-1', asset: other.id, amount: '10', address: destination, status: 'pending', chain_id: 10, tx_hash: null, created_at: at };
  account.value = { me: { balances: {} }, withdrawals: [withdrawal],
    deposits: [{ transfer: 'transfer-1', asset: real.id, amount: '20', chips: 20, status: 'credited', created_at: at - 1000 }] };
  account.changed.emit(account.value);
  const rows = () => root.querySelector('.history').querySelectorAll('li');
  const assertRows = () => {
    assert.deepEqual(rows().map((row) => row.querySelector('strong').textContent), ['10 ETH', '20 USDC']);
    assert.equal(rows()[1].querySelector('.pill').textContent, '+20');
  };
  assertRows();
  assert.equal(rows()[0].querySelector('.pill').textContent, t('cashier.status.pending'));
  assert.ok(rows()[0].querySelector('button')); // Cancellation is still available.
  assert.equal(root.querySelector('.seg-badge').textContent, '1');

  screen.update(route('balances'));
  assert.equal(root.querySelector('.history'), undefined);
  screen.update(historyRoute);
  assertRows();
  account.value.withdrawals = [{ ...withdrawal, status: 'confirmed' }];
  account.changed.emit(account.value);
  assertRows();
  assert.equal(rows()[0].querySelector('.pill').textContent, t('cashier.status.confirmed'));
  assert.equal(rows()[0].querySelector('button'), undefined);
  assert.equal(root.querySelector('.seg-badge'), undefined);
});
