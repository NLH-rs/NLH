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
