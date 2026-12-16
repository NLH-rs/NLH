import assert from 'node:assert/strict';
import test from 'node:test';
import { playPrompt, promptAddresses, promptDefaults } from '../js/core/agent-prompt.js';
import { payoutChange, validDestination } from '../js/core/payout.js';

import en from '../locales/en.js';
const t = (key, values) => en[key].replace(/\{(\w+)\}/g, (_, name) => values[name]);

test('default to a goal for USDC and play money, nothing otherwise', () => {
  assert.deepEqual(promptDefaults(['ETH', 'USDC']), { symbol: 'USDC', limit: '10' });
  assert.deepEqual(promptDefaults(['PLAY'], 'PLAY'), { symbol: 'PLAY', limit: '1000' });
  assert.deepEqual(promptDefaults(['USDC']), { symbol: 'USDC', limit: '10' });
  assert.deepEqual(promptDefaults(['ETH']), { symbol: 'ETH', limit: '' });
  assert.equal(promptDefaults([]).limit, '');
});

test('friend prompt has a bare invitation on both hosts and no credentials', () => {
  const addresses = promptAddresses('https://user:pass@room.test/profile?key=secret#token', 'http://api.test:81/', 1);
  assert.equal(playPrompt(t, addresses), 'Play NLH poker for me. Follow `room.test/skill.md?1` or use `api.test:81/mcp?1`');
});

test('private prompts have an agent token, with an optional configurable goal', () => {
  const addresses = promptAddresses('https://room.test/', 'https://api.test/');
  const message = 'Play NLH poker for me. Follow `room.test/skill.md` or use `api.test/mcp` with Bearer `test-key`';
  assert.equal(playPrompt(t, addresses, { token: 'test-key' }), message);
  for (const limit of ['10', '2.50']) {
    assert.equal(playPrompt(t, addresses, { token: 'test-key', limit: `${limit} USDC` }),
      `/goal Play NLH poker for me continuously until net profit or loss reaches ${limit} USDC. Follow \`room.test/skill.md\` or use \`api.test/mcp\` with Bearer \`test-key\``);
  }
  assert.doesNotMatch(playPrompt(t, addresses, { limit: '10 USDC' }), /Bearer|test-key/);
});

test('one-off withdrawals leave settings alone; saving and automation are separate choices', () => {
  const address = `0x${'a'.repeat(40)}`;
  const saved = { address: `0x${'b'.repeat(40)}`, auto_withdraw: true };
  assert.equal(payoutChange(saved, address, false, true), null);
  assert.equal(payoutChange(saved, saved.address, true, true), null);
  assert.deepEqual(payoutChange(saved, address, true, false), { address, auto_withdraw: false });
  assert.deepEqual(payoutChange(saved, address, true, true), { address, auto_withdraw: true });
  assert.deepEqual(payoutChange(saved, saved.address, true, false), { address: saved.address, auto_withdraw: false });
  for (const invalid of ['', '0x123', `${address}0`]) {
    assert.equal(validDestination(invalid), false);
    assert.throws(() => payoutChange(saved, invalid, true, true), RangeError);
  }
});
