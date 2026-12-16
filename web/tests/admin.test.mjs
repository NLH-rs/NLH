import assert from 'node:assert/strict';
import test from 'node:test';

globalThis.document = { documentElement: {}, addEventListener() {} };
globalThis.window = { addEventListener() {} };
globalThis.history = {};
Object.defineProperty(globalThis, 'localStorage', { value: { getItem: () => null } });
const api = await import('../js/core/api.js');
const { API_ORIGIN } = await import('../config.js');
const {
  DAY, SERIES_PERIODS, assetSeries, bucketRanges, niceTicks, playerSeries, readAdmin, adminMode, chartWidths,
  relativeChange, sparkPoints,
} = await import('../js/core/admin.js');
const { isPrivate, parse } = await import('../js/core/router.js');

test('the operator page is private and has no public canonical URL', () => {
  const route = parse(new URL('https://example.test/admin'));
  assert.equal(route.name, 'admin');
  assert.equal(route.canonical, null);
  assert.equal(isPrivate(route), true);
  assert.equal(parse(new URL('https://example.test/admin/treasury')).name, 'notfound');
});

test('every report is read-only and use a separate bearer at the trusted API', async (t) => {
  api.setToken('player');
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json({}));
  await Promise.all([
    readAdmin('treasury', 'operator'),
    readAdmin('revenue', 'operator', { since: 1_760_000_000_000 }),
    readAdmin('series', 'operator', { period: '30d' }),
    readAdmin('series', 'operator'),
    readAdmin('withdrawals', 'operator', { status: 'signed' }),
    readAdmin('deposits', 'operator', { status: 'credited' }),
  ]);
  const calls = fetch.mock.calls.map(({ arguments: [url, options] }) => {
    assert.equal(options.method, 'GET');
    assert.equal(options.body, undefined);
    assert.equal(options.headers.authorization, 'Bearer operator');
    assert.equal(options.cache, 'no-store');
    assert.equal(new URL(url).origin, API_ORIGIN);
    return url.slice(API_ORIGIN.length);
  });
  assert.deepEqual(calls, [
    '/v1/admin/treasury',
    '/v1/admin/revenue?since=1760000000000',
    '/v1/admin/series?period=30d',
    '/v1/admin/series?period=7d',
    '/v1/admin/withdrawals?limit=50&status=signed',
    '/v1/admin/deposits?limit=50&status=credited',
  ]);
  assert.throws(() => readAdmin('treasury', ''), /bearer required/i);
  assert.throws(() => readAdmin('../me', 'operator'), /unknown admin resource/i);
  assert.equal(fetch.mock.callCount(), 6);
});

test('admin auth failures never sign out the player, even if the token strings match', async (t) => {
  api.setToken('same-value');
  const expired = t.mock.fn();
  t.after(api.unauthorized.on(expired));
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json({}, { status: 401 }));
  await assert.rejects(readAdmin('treasury', 'same-value'), { status: 401 });
  assert.equal(expired.mock.callCount(), 0);
  fetch.mock.mockImplementation(async () => Response.json({}));
  await api.get('/v1/me');
  assert.equal(fetch.mock.calls[1].arguments[1].headers.authorization, 'Bearer same-value');
});

test('the all-deposits view requests both statuses and merges the newest 50 receipts', async (t) => {
  const fetch = t.mock.method(globalThis, 'fetch', async (url) => {
    const status = new URL(url).searchParams.get('status');
    return Response.json(Array.from({ length: 50 }, (_, i) => ({
      created_at: (50 - i) * 2 + (status === 'credited' ? 1 : 0), status,
    })));
  });
  const rows = await readAdmin('deposits', 'operator');
  assert.deepEqual(fetch.mock.calls.map((call) => new URL(call.arguments[0]).search),
    ['?limit=50&status=rejected', '?limit=50&status=credited']);
  assert.equal(rows.length, 50);
  assert.deepEqual(rows.slice(0, 3), [
    { created_at: 101, status: 'credited' },
    { created_at: 100, status: 'rejected' },
    { created_at: 99, status: 'credited' },
  ]);
  assert.equal(rows.at(-1).created_at, 52);
});

test('money categories come from asset kind, not asset ID, grants or symbol', () => {
  assert.equal(adminMode({ id: 'play', kind: 'erc20', symbol: 'PLAY' }), 'real');
  assert.equal(adminMode({ id: 'ether', kind: 'play', symbol: 'ETH' }), 'play');
  assert.equal(adminMode({ kind: 'native' }), 'real');
  assert.equal(adminMode({ id: 'removed', granted: '1000' }), 'unknown');
  assert.equal(adminMode(null), 'unknown');
});

test('bar geometry scales decimal-string ledger sums without overflowing or rounding the inputs', () => {
  assert.deepEqual(chartWidths(['0', '0', '0']), [0, 0, 0]);
  assert.deepEqual(chartWidths([
    '170141183460469231731687303715884105726',
    '340282366920938463463374607431768211452',
    '0',
  ]), [50, 100, 0]);
  assert.deepEqual(chartWidths([2, 3]), [66.6666, 100]);
});

const report = {
  period: '7d', from: 4 * DAY, to: 6 * DAY, bucket_ms: DAY / 12, previous_from: 2 * DAY,
  assets: [{
    asset: 'eth',
    revenue: { total: '340282366920938463463374607431768211455', previous: '30', buckets: ['340282366920938463463374607431768211455', '0'] },
    rake: '5', tournament_fee: '2', withdrawal_fee: '1',
    deposits: { total: '7', previous: null, buckets: ['3', '4'] },
    withdrawals: { total: '0', previous: '0', buckets: ['0', '0'] },
  }],
  players: {
    registered: 9,
    new: { total: 2, previous: 1, buckets: [1, 1] },
    active: { total: 3, previous: null, buckets: [2, 1] },
  },
};

test('series periods map the period selector to the server contract', () => {
  assert.deepEqual(SERIES_PERIODS, { 7: '7d', 30: '30d', 0: 'all' });
});

test('a series report becomes exact BigInt series per asset, zeros for unknown assets', () => {
  const eth = assetSeries(report, 'eth');
  assert.equal(eth.revenue.total, 340282366920938463463374607431768211455n);
  assert.equal(eth.revenue.previous, 30n);
  assert.deepEqual(eth.deposits.buckets, [3n, 4n]);
  assert.equal(eth.deposits.previous, null);
  assert.deepEqual(eth.kinds, { rake: 5n, tournament_fee: 2n, withdrawal_fee: 1n });
  const none = assetSeries(report, 'removed');
  assert.deepEqual(none.revenue, { total: 0n, previous: 0n, buckets: [0n, 0n] });
  assert.equal(assetSeries(undefined, 'eth'), null);
  assert.equal(assetSeries({ ...report, previous_from: report.from }, 'removed').revenue.previous, null);
});

test('buckets span from the report start by the server bucket length', () => {
  assert.deepEqual(bucketRanges(report), [
    { start: 4 * DAY, end: 4 * DAY + DAY / 12 },
    { start: 4 * DAY + DAY / 12, end: 4 * DAY + DAY / 6 },
  ]);
});

test('player counts pass through with their baselines', () => {
  assert.equal(playerSeries(report).registered, 9);
  assert.equal(playerSeries(report).new.previous, 1);
  assert.equal(playerSeries(report).active.previous, null);
  assert.equal(playerSeries(undefined), undefined);
});

test('period change is exact, signed and absent without a baseline', () => {
  assert.equal(relativeChange(150n, 100n), 0.5);
  assert.equal(relativeChange('50', '100'), -0.5);
  assert.equal(relativeChange(0, 100), -1);
  assert.equal(relativeChange(5, 0), null);
  assert.equal(relativeChange(5, null), null);
});

test('axes use whole-number ticks that cover the data', () => {
  assert.deepEqual(niceTicks(0), [0, 1]);
  assert.deepEqual(niceTicks(7), [0, 2, 4, 6, 8]);
  assert.deepEqual(niceTicks(100), [0, 50, 100]);
  for (const max of [1, 3, 99, 1234, 56_789, 1e9]) {
    const ticks = niceTicks(max);
    assert.equal(ticks[0], 0);
    assert.ok(ticks.at(-1) >= max, `${max} fits ${ticks.at(-1)}`);
    assert.ok(ticks.every(Number.isInteger));
    assert.ok(ticks.length <= 7);
  }
});

test('sparkline points stay inside the box and rise with the value', () => {
  const points = sparkPoints([0n, 5n, 10n], 100, 20, 2);
  assert.deepEqual(points[0], [2, 18]);
  assert.deepEqual(points[2], [98, 2]);
  assert.ok(points[1][1] < points[0][1] && points[1][1] > points[2][1]);
  assert.deepEqual(sparkPoints([0, 0], 100, 20, 2).map(([, y]) => y), [18, 18]);
  assert.equal(sparkPoints([3], 100, 20, 2).length, 1);
});
