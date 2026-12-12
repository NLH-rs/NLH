import assert from 'node:assert/strict';
import test from 'node:test';
import { preActionType, raisePresets, shoveOnly } from '../js/poker/betting.js';

test('pot raise adds the call to the pot, not to the price twice', () => {
  const hand = { current_bet: 20, pot: 70, legal: { to_call: 10, min_raise_to: 40, max_raise_to: 150 } };
  assert.deepEqual(raisePresets(hand).map((p) => p.value), [40, 60, 80, 100, 150]);
});

test('opening bets round to chips, skip duplicates and reserve the stack for All-in', () => {
  const presets = raisePresets({ current_bet: 0, pot: 7, legal: { to_call: 0, min_raise_to: 4, max_raise_to: 7 } });
  assert.deepEqual(presets, [
    { key: 'table.min', value: 4 },
    { key: 'table.threeQuarterPot', value: 5 },
    { key: 'table.tag.allin', value: 7 },
  ]);
});

test('a short raise or exact minimum shove needs one button, a capped call needs none', () => {
  const legal = { can_call: true, min_raise_to: null, max_raise_to: null, all_in_to: 15 };
  assert.equal(shoveOnly({ current_bet: 10, legal }), true);
  assert.equal(shoveOnly({ current_bet: 20, legal }), false);
  assert.equal(shoveOnly({ current_bet: 10, legal: { ...legal, all_in_to: null } }), false);
  assert.equal(shoveOnly({ current_bet: 10, legal: { ...legal, min_raise_to: 15, max_raise_to: 15 } }), true);
});

test('pre-actions respect the price and never substitute an aggressive all-in for Call any', () => {
  const legal = { can_call: true, can_fold: true, to_call: 5 };
  assert.equal(preActionType({ call: 4 }, legal), null);
  assert.equal(preActionType({ call: 5 }, legal), 'call');
  assert.equal(preActionType({ kind: 'check_fold' }, legal), 'fold');
  assert.equal(preActionType({ kind: 'check' }, legal), null);
  assert.equal(preActionType({ kind: 'call_any' }, { can_check: true }), 'check');
  assert.equal(preActionType({ kind: 'call_any' }, { all_in_to: 10 }), null);
});
