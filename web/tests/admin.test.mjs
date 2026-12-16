import assert from 'node:assert/strict';
import test from 'node:test';

globalThis.document = { documentElement: {}, addEventListener() {} };
globalThis.window = { addEventListener() {} };
globalThis.history = {};
Object.defineProperty(globalThis, 'localStorage', { value: { getItem: () => null } });
const api = await import('../js/core/api.js');
const { API_ORIGIN } = await import('../config.js');
const { readAdmin, adminMode, chartWidths } = await import('../js/core/admin.js');
const { isPrivate, parse } = await import('../js/core/router.js');

test('the operator page is private and has no public canonical URL', () => {
  const route = parse(new URL('https://example.test/admin'));
  assert.equal(route.name, 'admin');
  assert.equal(route.canonical, null);
  assert.equal(isPrivate(route), true);
  assert.equal(parse(new URL('https://example.test/admin/treasury')).name, 'notfound');
});

test('all four reports are read-only and use a separate bearer at the trusted API', async (t) => {
  api.setToken('player');
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json({}));
  await Promise.all([
    readAdmin('treasury', 'operator'),
    readAdmin('revenue', 'operator', { since: 1_760_000_000_000 }),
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
    '/v1/admin/withdrawals?limit=50&status=signed',
    '/v1/admin/deposits?limit=50&status=credited',
  ]);
  assert.throws(() => readAdmin('treasury', ''), /bearer required/i);
  assert.throws(() => readAdmin('../me', 'operator'), /unknown admin resource/i);
  assert.equal(fetch.mock.callCount(), 4);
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
