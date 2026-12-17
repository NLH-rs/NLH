import assert from 'node:assert/strict';
import test from 'node:test';
import { watchToken, createWalletFlow, depositTransaction, safeWalletIcon, sendDeposit, waitForReceipt, walletErrorKind, watchWallets } from '../js/core/deposit-wallet.js';

const recipient = `0x${'a'.repeat(40)}`;
const sender = `0x${'b'.repeat(40)}`;
const contract = `0x${'c'.repeat(40)}`;
const native = { kind: 'native', chain_id: 8453, unit: '1000000000000000' };
const token = { kind: 'erc20', chain_id: 8453, unit: '10000', contract };

test('native and ERC-20 deposits use exact base units and only transfer', () => {
  assert.deepEqual(depositTransaction(native, recipient, 2), { to: recipient, value: '0x71afd498d0000' });
  assert.deepEqual(depositTransaction(token, recipient, 2), {
    to: contract,
    data: `0xa9059cbb${'0'.repeat(24)}${recipient.slice(2)}${'0'.repeat(60)}4e20`,
  });
  assert.throws(() => depositTransaction(token, recipient, 0), RangeError);
  assert.throws(() => depositTransaction({ ...token, contract: null }, recipient, 1), RangeError);
  assert.throws(() => depositTransaction(native, 'broken', 1), RangeError);
});

test('wallet chain is verified before broadcast; switching or leaving can stop payment', async () => {
  const chainId = '0x2105';
  let active = '0x1';
  let allowSwitch = true;
  const calls = [];
  const provider = { async request(req) {
    calls.push(req);
    if (req.method === 'eth_requestAccounts') return [sender];
    if (req.method === 'eth_chainId') return active;
    if (req.method === 'wallet_switchEthereumChain' && allowSwitch) active = req.params[0].chainId;
    if (req.method === 'eth_sendTransaction') return `0x${'f'.repeat(64)}`;
  } };
  assert.equal(await sendDeposit(provider, native, recipient, 2), true);
  assert.deepEqual(calls.map(({ method }) => method), [
    'eth_requestAccounts', 'eth_chainId', 'wallet_switchEthereumChain', 'eth_chainId', 'eth_sendTransaction',
  ]);
  assert.deepEqual(calls.at(-1).params, [{ from: sender, chainId, to: recipient, value: '0x71afd498d0000' }]);
  allowSwitch = false;
  active = '0x1';
  calls.length = 0;
  await assert.rejects(() => sendDeposit(provider, native, recipient, 1), /different chain/);
  assert.equal(calls.some(({ method }) => method === 'eth_sendTransaction'), false);
  calls.length = 0;
  assert.equal(await sendDeposit(provider, native, recipient, 1, () => false), false);
  assert.deepEqual(calls.map(({ method }) => method), ['eth_requestAccounts']);
});

test('provider discovery deduplicates announced wallets and stops listening on close', () => {
  globalThis.window = new EventTarget();
  window.ethereum = { request() {} };
  const first = { request() {} };
  const second = { request() {} };
  const announce = (provider, uuid) => window.dispatchEvent(new CustomEvent('eip6963:announceProvider', {
    detail: { provider, info: { uuid, name: uuid } },
  }));
  window.addEventListener('eip6963:requestProvider', () => {
    announce(first, 'First');
    announce(first, 'Duplicate');
  }, { once: true });
  const values = [];
  const close = new AbortController();
  watchWallets((wallets) => values.push(wallets), close.signal);
  announce(second, 'Second');
  close.abort();
  announce({ request() {} }, 'Ignored');
  assert.deepEqual(values.map((wallets) => wallets.map(({ name }) => name)), [['First'], ['First', 'Second']]);
  const fallback = new AbortController();
  watchWallets((wallets) => assert.equal(wallets[0].provider, window.ethereum), fallback.signal);
  fallback.abort();
});

const png = 'data:image/png;base64,iVBORw0KGgo=';

test('wallet icons accept only inline images and announcements keep sanitized metadata', () => {
  assert.equal(safeWalletIcon(png), png);
  for (const bad of ['https://evil.example/x.png', 'javascript:alert(1)', 'data:text/html;base64,PHA+', 'data:image/svg+xml,<svg onload=1>', `${png}"onerror="x`, 5, null]) {
    assert.equal(safeWalletIcon(bad), null);
  }
  globalThis.window = new EventTarget();
  delete window.ethereum;
  const provider = { request() {} };
  const seen = [];
  const close = new AbortController();
  watchWallets((wallets) => seen.push(wallets), close.signal);
  window.dispatchEvent(new CustomEvent('eip6963:announceProvider', {
    detail: { provider, info: { uuid: 'u', name: ' Fox ', icon: 'https://x/y.png', rdns: 'io.fox' } },
  }));
  close.abort();
  assert.deepEqual(seen.at(-1).map(({ name, icon, rdns }) => [name, icon, rdns]), [['Fox', null, 'io.fox']]);
});

test('a legacy provider is upgraded in place when it announces, never duplicated', () => {
  globalThis.window = new EventTarget();
  const provider = { request() {} };
  window.ethereum = provider;
  const seen = [];
  const close = new AbortController();
  watchWallets((wallets) => seen.push(wallets), close.signal);
  window.dispatchEvent(new CustomEvent('eip6963:announceProvider', { detail: { provider, info: { uuid: 'u', name: 'Fox', icon: png } } }));
  close.abort();
  assert.deepEqual(seen.map((wallets) => wallets.map((w) => w.name)), [[undefined], ['Fox']]);
  assert.equal(seen[1][0].icon, png);
});

test('wallet errors are classified by EIP-1193 code', () => {
  assert.equal(walletErrorKind({ code: 4001 }), 'rejected');
  assert.equal(walletErrorKind({ code: -32002 }), 'pending');
  assert.equal(walletErrorKind({ error: { code: 4001 } }), 'rejected');
  assert.equal(walletErrorKind(new Error('x')), 'failed');
});

test('receipts resolve confirmed, failed or pending without waiting forever', async () => {
  const answers = [null, { status: 'boom' }];
  const provider = { async request() { const next = answers.shift(); if (next === undefined) throw new Error('rpc'); return next; } };
  const wait = async () => {};
  assert.equal(await waitForReceipt(provider, '0x1', () => true, { wait }), 'confirmed');
  assert.equal(await waitForReceipt({ request: async () => ({ status: '0x0' }) }, '0x1', () => true, { wait }), 'failed');
  assert.equal(await waitForReceipt({ request: async () => null }, '0x1', () => true, { wait, interval: 10, timeout: 30 }), 'pending');
  assert.equal(await waitForReceipt({ request: async () => null }, '0x1', () => false, { wait }), 'pending');
});

const deferred = () => {
  let resolve; let reject;
  const promise = new Promise((a, b) => { resolve = a; reject = b; });
  return { promise, resolve, reject };
};

test('flow walks connecting, signing, submitted and confirmed', async () => {
  const seen = [];
  const receipt = deferred();
  const flow = createWalletFlow({
    onChange: ({ status }) => seen.push(status),
    send: async (_p, _a, _r, _c, current, { step, onHash }) => {
      step('connecting'); step('switching'); step('signing');
      assert.equal(current(), true);
      onHash(`0x${'f'.repeat(64)}`);
      return true;
    },
    receipt: () => receipt.promise,
  });
  assert.equal(await flow.start({}, native, recipient, 1), true);
  assert.equal(flow.busy, false);
  receipt.resolve('confirmed');
  await receipt.promise;
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(seen, ['connecting', 'connecting', 'switching', 'signing', 'submitted', 'confirmed']);
});

test('a reverted receipt is an error', async () => {
  const flow = createWalletFlow({
    send: async (...args) => { args[5].onHash('0x1'); return true; },
    receipt: async () => 'failed',
  });
  await flow.start({}, native, recipient, 1);
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(flow.state, { status: 'error', reason: 'reverted', hash: '0x1' });
});

test('rejection and pending prompts return to a usable error state, then can retry', async () => {
  const outcomes = [{ code: 4001 }, { code: -32002 }, null];
  const flow = createWalletFlow({ send: async () => {
    const next = outcomes.shift();
    if (next) throw Object.assign(new Error('wallet'), next);
    return true;
  } });
  assert.equal(await flow.start({}, native, recipient, 1), false);
  assert.deepEqual(flow.state, { status: 'error', reason: 'rejected' });
  assert.equal(flow.busy, false);
  await flow.start({}, native, recipient, 1);
  assert.equal(flow.state.reason, 'pending');
  assert.equal(await flow.start({}, native, recipient, 1), true);
});

test('double submit is ignored, and reset abandons a stuck wallet prompt', async () => {
  const stuck = deferred();
  let sends = 0;
  const flow = createWalletFlow({ send: async (_p, _a, _r, _c, current, { step }) => {
    sends++;
    step('signing');
    await stuck.promise;
    assert.equal(current(), false);
    return true;
  } });
  const first = flow.start({}, native, recipient, 1);
  assert.equal(flow.busy, true);
  assert.equal(await flow.start({}, native, recipient, 1), false);
  assert.equal(sends, 1);
  flow.reset('changed');
  assert.deepEqual(flow.state, { status: 'idle', notice: 'changed' });
  assert.equal(flow.busy, false);
  stuck.resolve();
  assert.equal(await first, false);
  assert.equal(flow.state.status, 'idle');
});

test('watchToken connects, switches to the token network and lists the ERC-20 contract', async () => {
  const calls = [];
  const provider = { async request(request) { calls.push(request); return request.method === 'eth_chainId' ? '0x1' : true; } };
  const asset = { kind: 'erc20', chain_id: 10, symbol: 'USDT', decimals: 6, contract: `0x${'d'.repeat(40)}` };
  await watchToken(provider, asset);
  assert.deepEqual(calls.map((c) => c.method), ['eth_requestAccounts', 'eth_chainId', 'wallet_switchEthereumChain', 'wallet_watchAsset']);
  assert.deepEqual(calls[2].params, [{ chainId: '0xa' }]);
  assert.deepEqual(calls[3].params, { type: 'ERC20', options: { address: asset.contract, symbol: 'USDT', decimals: 6 } });
  await assert.rejects(() => watchToken(provider, { ...asset, kind: 'native' }), RangeError);
});
