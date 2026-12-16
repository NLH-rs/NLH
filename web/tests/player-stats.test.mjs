import assert from 'node:assert/strict';
import test from 'node:test';
import { combineStats, segmentHands, tableSizes } from '../js/core/player-stats.js';

test('table size summaries weight opportunities and dealt hands independently', () => {
  const segment = (count, sample, rate, hands) => ({ stats: {
    ats: { count, sample_size: sample, rate: sample ? count / sample : null },
    bb_per_100: { rate, sample_size: hands },
  } });
  const first = segment(0, 0, -50, 10);
  const second = segment(1, 1, 10, 90);
  assert.deepEqual(combineStats([first, second]), {
    ats: { count: 1, sample_size: 1, rate: 1 },
    bb_per_100: { rate: 4, sample_size: 100 },
  });
  assert.equal(combineStats([first, first]).ats.rate, null);
  assert.equal(combineStats([second, segment(0, 3, 0, 30)]).ats.rate, .25);
});

test('table sizes count tables and hands per size, smallest first', () => {
  const segment = (dealt, hands) => ({ dealt, stats: { bb_per_100: { rate: 0, sample_size: hands } } });
  assert.deepEqual(tableSizes([segment(6, 40), segment(2, 10), segment(6, 60), segment(9, 5)]), [
    { size: 2, tables: 1, hands: 10 },
    { size: 6, tables: 2, hands: 100 },
    { size: 9, tables: 1, hands: 5 },
  ]);
  assert.deepEqual(tableSizes([]), []);
  assert.equal(segmentHands({ stats: {} }), 0);
});
