import assert from 'node:assert/strict';
import test from 'node:test';

globalThis.document = { documentElement: {} };
globalThis.location = new URL('https://room.example/?api=https://other.example');
globalThis.localStorage = { getItem: (key) => key === 'nlh.api' ? 'https://other.example' : null };
const api = await import('../js/core/api.js');
const { API_ORIGIN } = await import('../config.js');

test('public leaderboard never sends the session token', async (t) => {
  api.setToken('session');
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json({ total: 0, players: [] }));
  await api.fetchBenchmarks(new URLSearchParams({ mode: 'agent' }));
  const [url, options] = fetch.mock.calls[0].arguments;
  assert.equal(url, `${API_ORIGIN}/v1/benchmarks?mode=agent`);
  assert.equal(options.headers.authorization, undefined);
});

test('links and stored overrides cannot redirect authenticated requests', async (t) => {
  api.setToken('session');
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json({}));
  await api.get('/v1/me');
  const [url, options] = fetch.mock.calls[0].arguments;
  assert.notEqual(API_ORIGIN, 'https://other.example');
  assert.equal(url, `${API_ORIGIN}/v1/me`);
  assert.equal(options.headers.authorization, 'Bearer session');
});

test('only a rejection of the current session signs the player out', async (t) => {
  const expired = t.mock.fn();
  t.after(api.unauthorized.on(expired));
  t.mock.method(globalThis, 'fetch', async () => Response.json({ message: 'expired' }, { status: 401 }));
  api.setToken('old');
  const late = api.get('/v1/me');
  api.setToken('new');
  await assert.rejects(late, { status: 401 });
  await assert.rejects(api.get('/v1/me', { bearer: 'candidate' }), { status: 401 });
  assert.equal(expired.mock.callCount(), 0);
  await assert.rejects(api.get('/v1/me'), { status: 401 });
  assert.equal(expired.mock.callCount(), 1);
});
