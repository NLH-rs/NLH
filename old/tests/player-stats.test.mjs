import assert from 'node:assert/strict';
import test from 'node:test';
import { combineStats } from '../js/core/player-stats.js';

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
