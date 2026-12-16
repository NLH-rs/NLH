import assert from 'node:assert/strict';
import test from 'node:test';
import { depositTransaction, sendDeposit, watchWallets } from '../js/core/deposit-wallet.js';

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
