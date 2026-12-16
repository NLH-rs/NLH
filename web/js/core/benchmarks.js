export const PAGE_SIZE = 25;

// The date picker uses local calendar days, just like the displayed timestamps.
// Advance by a calendar day, not 24 hours: DST days may be shorter or longer.
export function benchmarkQuery(filters, offset) {
  const query = new URLSearchParams({ limit: PAGE_SIZE, offset });
  for (const [key, value] of filters) {
    if (!value.trim()) continue;
    if (key === 'from' || key === 'to') {
      const date = new Date(`${value}T00:00:00`);
      if (key === 'to') date.setDate(date.getDate() + 1);
      query.set(key, Math.max(0, date.getTime()));
    } else query.set(key, value.trim());
  }
  return query;
}

export const FILTER_DEFAULTS = {
  mode: 'all', kind: 'all', asset: '', from: '', to: '', player: '', min_hands: '', sort: 'bb_per_100', order: 'desc',
};
const CHOICES = {
  mode: ['all', 'agent'],
  kind: ['all', 'cash', 'tournament'],
  sort: ['bb_per_100', 'net_bb', 'hands', 'last_played', 'name'],
  order: ['desc', 'asc'],
};

/** The filters in a page address: unknown fields are dropped and unknown choices fall back to the default. */
export function readFilters(params) {
  const filters = { ...FILTER_DEFAULTS };
  for (const key of Object.keys(filters)) {
    const value = (params.get(key) ?? '').trim();
    if (value && (!CHOICES[key] || CHOICES[key].includes(value))) filters[key] = value;
  }
  return filters;
}

/** The page address for filters and an offset; defaults are left out to keep it short. */
export function benchmarkPath(filters, offset = 0) {
  const search = new URLSearchParams();
  for (const [key, value] of Object.entries(filters)) {
    const text = String(value ?? '').trim();
    if (text && text !== FILTER_DEFAULTS[key]) search.set(key, text);
  }
  if (offset) search.set('offset', offset);
  const text = search.toString();
  return text ? `/benchmarks?${text}` : '/benchmarks';
}
