// Combine disjoint samples, not percentages. BB/100 is already normalized
// per hand by the server, so its weights are dealt hands, not chip amounts.
export function combineStats(segments) {
  if (!segments.length) return null;
  if (segments.length === 1) return segments[0].stats;
  const result = {};
  for (const key of Object.keys(segments[0].stats)) {
    const winRate = key === 'bb_per_100';
    let sample = 0;
    let total = 0;
    for (const { stats } of segments) {
      const metric = stats[key];
      sample += metric.sample_size;
      total += winRate ? (metric.rate ?? 0) * metric.sample_size : metric.count;
    }
    result[key] = { sample_size: sample, rate: sample ? total / sample : null };
    if (!winRate) result[key].count = total;
  }
  return result;
}

/** Hands behind a segment: the BB/100 sample counts every dealt hand. */
export const segmentHands = (segment) => segment.stats.bb_per_100?.sample_size ?? 0;

/** One entry per table size, smallest first: `{ size, tables, hands }`. */
export function tableSizes(segments) {
  const sizes = new Map();
  for (const segment of segments) {
    const entry = sizes.get(segment.dealt) ?? { size: segment.dealt, tables: 0, hands: 0 };
    entry.tables += 1;
    entry.hands += segmentHands(segment);
    sizes.set(segment.dealt, entry);
  }
  return [...sizes.values()].sort((a, b) => a.size - b.size);
}
