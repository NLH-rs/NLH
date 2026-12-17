import assert from 'node:assert/strict';
import test from 'node:test';
import { Emitter } from '../js/core/emitter.js';
import { depositArrived, followDeposits, outcome, takeFresh } from '../js/core/deposit-watch.js';

const deposit = (transfer, extra = {}) => ({ transfer, status: 'credited', chips: 5, ...extra });

test('takeFresh returns each deposit once', () => {
  const seen = new Set();
  assert.deepEqual(takeFresh(seen, [deposit('a'), deposit('b')]).map(d => d.transfer), ['a', 'b']);
  assert.deepEqual(takeFresh(seen, [deposit('c'), deposit('a')]).map(d => d.transfer), ['c']);
  assert.deepEqual(takeFresh(seen, undefined), []);
});

test('the first account read is the baseline, later deposits are announced', () => {
  const account = { changed: new Emitter() };
  followDeposits(account);
  const arrivals = [];
  depositArrived.on(list => arrivals.push(list.map(d => d.transfer)));
  account.changed.emit({ deposits: [deposit('old')] });
  assert.deepEqual(arrivals, []);
  account.changed.emit({ deposits: [deposit('old')] });
  assert.deepEqual(arrivals, []);
  account.changed.emit({ deposits: [deposit('new'), deposit('old')] });
  assert.deepEqual(arrivals, [['new']]);
  account.changed.emit(null);
  account.changed.emit({ deposits: [deposit('new'), deposit('old')] });
  assert.deepEqual(arrivals, [['new']]);
});

test('outcome tells credited, dust and rejected apart', () => {
  assert.equal(outcome(deposit('a')), 'credited');
  assert.equal(outcome(deposit('a', { chips: 0 })), 'dust');
  assert.equal(outcome(deposit('a', { status: 'rejected', chips: 0 })), 'rejected');
});
