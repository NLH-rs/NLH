import assert from 'node:assert/strict';
import test from 'node:test';
import { benchmarkQuery, PAGE_SIZE } from '../js/core/benchmarks.js';

test('leaderboard covers both inclusive local dates, including a DST transition', () => {
  const query = benchmarkQuery(new URLSearchParams({ from: '2026-03-07', to: '2026-03-08' }), 0);
  assert.equal(+query.get('from'), new Date(2026, 2, 7).getTime());
  assert.equal(+query.get('to'), new Date(2026, 2, 9).getTime());
});

test('pagination keeps filters, trims the player and omits empty fields', () => {
  const filters = new URLSearchParams({ player: ' A&B ', mode: 'agent', kind: 'cash', sort: 'hands', order: 'asc', min_hands: '500', asset: '', from: '', to: '' });
  assert.deepEqual(Object.fromEntries(benchmarkQuery(filters, PAGE_SIZE)), {
    player: 'A&B', mode: 'agent', kind: 'cash', sort: 'hands', order: 'asc',
    min_hands: '500', limit: String(PAGE_SIZE), offset: String(PAGE_SIZE),
  });
});
