import assert from 'node:assert/strict';
import test from 'node:test';
import { benchmarkPath, benchmarkQuery, FILTER_DEFAULTS, PAGE_SIZE, readFilters } from '../js/core/benchmarks.js';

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

test('filters read from the address ignore unknown choices and trim text', () => {
  const filters = readFilters(new URLSearchParams({ mode: 'robot', kind: 'cash', sort: 'hands', order: 'up', player: ' Ann ', other: 'x' }));
  assert.deepEqual(filters, { ...FILTER_DEFAULTS, kind: 'cash', sort: 'hands', player: 'Ann' });
  assert.deepEqual(readFilters(new URLSearchParams()), FILTER_DEFAULTS);
});

test('addresses omit defaults and round-trip through the filters', () => {
  assert.equal(benchmarkPath(FILTER_DEFAULTS), '/benchmarks');
  const filters = { ...FILTER_DEFAULTS, mode: 'agent', player: 'A&B', order: 'asc' };
  const path = benchmarkPath(filters, PAGE_SIZE);
  assert.equal(path, `/benchmarks?mode=agent&player=A%26B&order=asc&offset=${PAGE_SIZE}`);
  assert.deepEqual(readFilters(new URL(path, 'http://x').searchParams), filters);
});
