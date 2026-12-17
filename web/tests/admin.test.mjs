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
  relativeChange, sparkPoints, usdMicro, commonValue, splitAssets, topParts, sumRows, aggregateSeries, netFlow, signedChange,
  healthReport, readOpenWithdrawals, walletComparison,
} = await import('../js/core/admin.js');
const { explorerAddressUrl, explorerTxUrl } = await import('../js/ui/chains.js');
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

const ASSETS = {
  eth: { id: 'eth', kind: 'native', symbol: 'ETH', decimals: 18, unit: '1000000000000', chain_id: 8453, chain: 'Base', usd_price: 2500 },
  usdc: { id: 'usdc', kind: 'erc20', symbol: 'USDC', decimals: 6, unit: '10000', chain_id: 8453, chain: 'Base', usd_price: 1 },
  odd: { id: 'odd', kind: 'erc20', symbol: 'ODD', decimals: 18, unit: '1', chain_id: 8453, chain: 'Base' },
  play: { id: 'play', kind: 'play', symbol: 'PLAY', decimals: null, unit: null },
};
const assetOf = (id) => ASSETS[id] ?? null;

test('wallet comparisons never substitute another asset or treat a failed read as zero', () => {
  const rows = [{ asset: 'eth', holds: '12' }, { asset: 'usdc', holds: '100' }, { asset: 'odd', holds: '7' }];
  const tr = { hot_wallet: { balances: { eth: { chips: '0' }, usdc: { chips: null, error: 'rpc' } } } };
  const compare = (scope) => walletComparison({ rows, tr, ...scope }, ['holds'], assetOf);
  assert.deepEqual(compare({ row: rows[0] }), { available: true, unreadable: [], wallet: 0n, owed: 12n });
  for (const row of rows.slice(1)) {
    assert.deepEqual(compare({ row }), { available: false, unreadable: [row.asset], wallet: 0n, owed: 0n });
  }
  assert.deepEqual(compare({ agg: true, included: ['eth', 'usdc'] }),
    { available: true, unreadable: ['usdc'], wallet: 0n, owed: 30_000n });
});

test('chips become exact micro-USD from the quote, without float drift', () => {
  // 1 chip of ETH = 10^12 wei = 10^-6 ETH = 0.0025 USD = 2500 micro-USD.
  assert.equal(usdMicro(1, ASSETS.eth), 2500n);
  assert.equal(usdMicro(100, ASSETS.usdc), 1_000_000n);
  assert.equal(usdMicro('340282366920938463463374607431768211455', ASSETS.usdc), 340282366920938463463374607431768211455n * 10_000n);
  assert.equal(usdMicro(1, ASSETS.odd), null);
  assert.equal(usdMicro(1, { ...ASSETS.eth, usd_price: 0 }), null);
  assert.equal(usdMicro(1, { ...ASSETS.eth, usd_price: Number.NaN }), null);
  assert.equal(usdMicro(1, ASSETS.play), null);
  assert.equal(commonValue(ASSETS.play, '7'), 7n);
  assert.equal(commonValue(null, 1), null);
});

test('assets without a price are excluded, never guessed', () => {
  assert.deepEqual(splitAssets(['eth', 'odd', 'gone', 'usdc'], assetOf), { included: ['eth', 'usdc'], excluded: ['odd', 'gone'] });
  const rows = [{ asset: 'eth', balances: '10', escrow: '2' }, { asset: 'odd', balances: '99', escrow: '0' }, { asset: 'usdc', balances: '100', escrow: '0' }];
  const sum = sumRows(rows, ['balances', 'escrow'], assetOf);
  assert.equal(sum.total, 30_000n + 1_000_000n);
  assert.deepEqual(sum.parts.map((p) => p.asset), ['eth', 'usdc']);
});

test('top contributors carry exact shares and the remainder', () => {
  const { top, rest, total } = topParts([
    { asset: 'a', value: 600n }, { asset: 'b', value: 300n }, { asset: 'c', value: 60n }, { asset: 'd', value: 40n }, { asset: 'z', value: 0n },
  ], 2);
  assert.deepEqual(top.map((p) => [p.asset, p.share]), [['a', 60], ['b', 30]]);
  assert.deepEqual(rest, { value: 100n, share: 10, count: 2 });
  assert.equal(total, 1000n);
  assert.deepEqual(topParts([], 2).top, []);
});

const multi = {
  ...report,
  previous_from: 2 * DAY,
  assets: [
    { asset: 'eth', revenue: { total: '4', previous: '2', buckets: ['1', '3'] }, rake: '3', tournament_fee: '1', withdrawal_fee: '0',
      deposits: { total: '10', previous: '5', buckets: ['4', '6'] }, withdrawals: { total: '2', previous: '1', buckets: ['2', '0'] } },
    { asset: 'usdc', revenue: { total: '100', previous: '0', buckets: ['100', '0'] }, rake: '100', tournament_fee: '0', withdrawal_fee: '0',
      deposits: { total: '100', previous: '0', buckets: ['0', '100'] }, withdrawals: { total: '0', previous: '0', buckets: ['0', '0'] } },
    { asset: 'odd', revenue: { total: '9', previous: '9', buckets: ['9', '0'] }, rake: '9', tournament_fee: '0', withdrawal_fee: '0',
      deposits: { total: '9', previous: '9', buckets: ['9', '0'] }, withdrawals: { total: '0', previous: '0', buckets: ['0', '0'] } },
  ],
};

test('a series of many assets is added in USD with per-asset parts and the excluded ones', () => {
  const all = aggregateSeries(multi, ['eth', 'usdc', 'odd'], assetOf);
  assert.deepEqual(all.excluded, ['odd']);
  assert.equal(all.revenue.total, 4n * 2500n + 1_000_000n);
  assert.equal(all.revenue.previous, 5000n);
  assert.deepEqual(all.deposits.buckets, [10_000n, 1_000_000n + 15_000n]);
  assert.deepEqual(all.kinds, { rake: 3n * 2500n + 1_000_000n, tournament_fee: 2500n, withdrawal_fee: 0n });
  assert.deepEqual(all.parts.deposits.map((p) => p.asset), ['eth', 'usdc']);
  assert.equal(aggregateSeries(report, ['eth'], assetOf).deposits.previous, null);
  const none = aggregateSeries(multi, ['odd'], assetOf);
  assert.deepEqual(none.revenue, { total: 0n, previous: 0n, buckets: [0n, 0n] });
  assert.equal(aggregateSeries(undefined, ['eth'], assetOf), null);
});

test('large sums stay exact', () => {
  const huge = '340282366920938463463374607431768211455';
  const big = { ...multi, assets: [{ ...multi.assets[1], revenue: { total: huge, previous: null, buckets: [huge, '0'] } }] };
  const all = aggregateSeries({ ...big, previous_from: big.from }, ['usdc'], assetOf);
  assert.equal(all.revenue.total, BigInt(huge) * 10_000n);
  assert.equal(all.revenue.previous, null);
});

test('net flow and signed change handle negatives and missing baselines', () => {
  const flow = netFlow({ deposits: { total: 5n, previous: 10n, buckets: [5n, 0n] }, withdrawals: { total: 8n, previous: 2n, buckets: [0n, 8n] } });
  assert.deepEqual(flow, { total: -3n, previous: 8n, buckets: [5n, -8n] });
  assert.equal(netFlow({ deposits: { total: 1n, previous: null, buckets: [1n] }, withdrawals: { total: 0n, previous: 0n, buckets: [0n] } }).previous, null);
  assert.equal(signedChange(-3n, 8n), -1.375);
  assert.equal(signedChange(5n, -10n), 1.5);
  assert.equal(signedChange(5n, 0n), null);
  assert.equal(signedChange(5n, null), null);
});

const treasury = {
  invariant_ok: true,
  assets: [
    { asset: 'eth', holds: '50', open_withdrawals: 2, rejected_deposits: 1, invariant_ok: true },
    { asset: 'usdc', holds: '0', open_withdrawals: 0, rejected_deposits: 0, invariant_ok: true },
  ],
  games: { tables: 3, tournaments: 1 },
  hot_wallet: { address: '0xabc', balances: {
    eth: { base_units: '0', chips: '10', error: null },
    usdc: { base_units: '5', chips: null, error: 'rpc' },
  } },
};

test('health flags uncovered withdrawals, unreadable balances, empty gas, rejected deposits and the oldest open withdrawal', () => {
  const health = healthReport({
    treasury, assetOf, report,
    open: { rows: [{ created_at: 10, status: 'signed' }, { created_at: 20, status: 'pending' }], truncated: false },
  });
  assert.equal(health.ledger.ok, true);
  assert.deepEqual(health.coverage.short, [{ asset: 'eth', wallet: 10n, holds: 50n }]);
  assert.deepEqual(health.coverage.unreadable, ['usdc']);
  assert.deepEqual(health.gas, [{ chainId: 8453, chain: 'Base', asset: 'eth' }]);
  assert.deepEqual([health.withdrawals.open, health.withdrawals.oldest, health.withdrawals.oldestStatus], [2, 10, 'signed']);
  assert.deepEqual(health.rejected, { count: 1, assets: ['eth'] });
  assert.deepEqual(health.games, { tables: 3, tournaments: 1 });
  assert.deepEqual(health.players, { registered: 9, active: 3 });
});

test('health reports a broken ledger and a missing wallet with held funds', () => {
  const broken = healthReport({
    treasury: { ...treasury, invariant_ok: false, hot_wallet: null, assets: [{ ...treasury.assets[0], invariant_ok: false }] }, assetOf,
  });
  assert.equal(broken.ledger.ok, false);
  assert.deepEqual(broken.ledger.failing, ['eth']);
  assert.equal(broken.coverage.noWallet, true);
  assert.equal(healthReport({ assetOf }).ledger.ok, false);
});

test('open withdrawals are read per status, oldest first, and a full list is marked truncated', async (t) => {
  const fetch = t.mock.method(globalThis, 'fetch', async (url) => {
    const status = new URL(url).searchParams.get('status');
    return Response.json(status === 'pending'
      ? Array.from({ length: 50 }, (_, i) => ({ created_at: 100 - i, status }))
      : [{ created_at: 7, status }]);
  });
  const open = await readOpenWithdrawals('operator');
  assert.deepEqual(fetch.mock.calls.map((call) => new URL(call.arguments[0]).searchParams.get('status')), ['pending', 'signed', 'broadcast']);
  assert.equal(open.rows[0].created_at, 7);
  assert.equal(open.truncated, true);
});

test('explorer links need a known https explorer and plain path characters', () => {
  const assets = [
    { chain_id: 1, explorer_url: null }, { chain_id: 1, explorer_url: 'https://etherscan.io/' },
    { chain_id: 8453, explorer_url: 'http://insecure.example' }, { chain_id: 10, explorer_url: 'https://optimistic.etherscan.io' },
  ];
  const address = '0x70997970c51812dc3a010c7d01b50e0d17dc79c8';
  assert.equal(explorerAddressUrl(assets, 1, address), `https://etherscan.io/address/${address}`);
  assert.equal(explorerTxUrl(assets, 10, '0xabc'), 'https://optimistic.etherscan.io/tx/0xabc');
  assert.equal(explorerAddressUrl(assets, 8453, address), null);
  assert.equal(explorerAddressUrl(assets, 999, address), null);
  assert.equal(explorerAddressUrl(assets, null, address), null);
  assert.equal(explorerAddressUrl(assets, 1, ''), null);
  assert.equal(explorerAddressUrl(assets, 1, '../x?y'), null);
  assert.equal(explorerTxUrl(assets, 1, '0x1/../..'), null);
});

test('dollars are written exactly from micro-USD, compactly on axes', async () => {
  const { usdUnit, chipsUnit } = await import('../js/screens/admin-units.js');
  const usd = usdUnit();
  assert.equal(usd.exact(1_234_567_890_123_456_789n), '$1,234,567,890,123.45');
  assert.equal(usd.exact(-2_500_000n), '-$2.50');
  assert.equal(usd.compact(2_500n), '$0.00');
  assert.equal(usd.compact(1_250_000_000n), '$1.3K');
  assert.equal(usd.compact(12_000_000n), '$12.00');
  assert.equal(chipsUnit().exact(1234567n), '1,234,567');
  assert.equal(chipsUnit().average(2n, 3), '0.67');
  assert.equal(chipsUnit().average(9007199254740993n, 2), '4,503,599,627,370,496.5');
  assert.equal(usd.average(30_000n, 2), '$0.02');
});
