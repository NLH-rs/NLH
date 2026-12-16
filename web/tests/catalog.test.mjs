import assert from 'node:assert/strict';
import test from 'node:test';
import { filterCatalog, prizePool, projectedField, runningGames, ticketList } from '../js/core/catalog.js';

const registering = {
  lobby: 'sit-and-go', phase: 'registering', min_entrants: 2, max_entrants: 6,
  entry_fee: 500, fee: 50, entrants: 1, prize_pool: 500,
};

test('network chips count only the selected cash table size and search', () => {
  const games = [
    { chain: 'Ethereum', seats: 2, name: 'ETH heads-up' },
    { chain: 'Ethereum', seats: 6, name: 'USDC 6-max' },
    { chain: 'Ethereum', seats: 9, name: 'ETH full ring' },
    { chain: 'Polygon', seats: 6, name: 'USDC 6-max' },
    { chain: 'Polygon', seats: 9, name: 'POL full ring' },
  ];
  const options = {
    category: game => game.seats === 2 ? 1 : game.seats <= 6 ? 2 : 3,
    network: game => game.chain,
    searchText: game => game.name,
    selectedCategory: 3,
    query: '',
    selectedNetwork: 'all',
  };
  const all = filterCatalog(games, options);
  assert.equal(all.total, 2);
  assert.deepEqual([...all.counts], [['Ethereum', 1], ['Polygon', 1]]);
  const polygon = filterCatalog(games, { ...options, selectedNetwork: 'Polygon' });
  assert.deepEqual(polygon.items.map(g => g.name), ['POL full ring']);
  assert.equal(polygon.total, 2);
  assert.deepEqual([...filterCatalog(games, { ...options, query: 'ETH' }).counts], [['Ethereum', 1]]);
});

test('network chips count only tournaments in the selected status', () => {
  const tournaments = [
    { chain: 'Ethereum', phase: 'registering', name: 'ETH Sit&Go' },
    { chain: 'Ethereum', phase: 'running', name: 'USDC Turbo' },
    { chain: 'Polygon', phase: 'running', name: 'POL Full ring' },
    { chain: 'Polygon', phase: 'finished', name: 'POL Classic' },
  ];
  const result = filterCatalog(tournaments, {
    category: item => ({ registering: 1, running: 2, finished: 3 })[item.phase],
    network: item => item.chain,
    searchText: item => item.name,
    selectedCategory: 2,
    query: '',
    selectedNetwork: 'all',
  });
  assert.deepEqual([...result.counts], [['Ethereum', 1], ['Polygon', 1]]);
  assert.deepEqual(filterCatalog(tournaments, {
    category: item => ({ registering: 1, running: 2, finished: 3 })[item.phase],
    network: item => item.chain,
    searchText: item => item.name,
    selectedCategory: 2,
    query: '',
    selectedNetwork: 'Polygon',
  }).items.map(item => item.name), ['POL Full ring']);
});

test('lobby prizes show the full field, excluding fees, even before the first entry', () => {
  for (const entrants of [0, 1, 5, 6]) {
    assert.equal(prizePool({ ...registering, entrants }), 3000n);
  }
  assert.equal(prizePool({ ...registering, entry_fee: '9007199254740993' }), 54043195528445958n);
});

test('hosted projections respect early starts, settled pools and refunds are authoritative', () => {
  assert.equal(projectedField(registering, 0, null), 2);
  assert.equal(prizePool({ ...registering, lobby: null, entrants: 4 }), 2000n);
  for (const phase of ['running', 'finished']) {
    assert.equal(prizePool({ ...registering, phase }), 500n);
  }
  assert.equal(prizePool({ ...registering, phase: 'cancelled' }), 0n);
});

test('live catalog updates retain unchanged tickets, reorder by rank and restore focus', () => {
  const children = [];
  const doc = { activeElement: null };
  const grid = {
    ownerDocument: doc,
    get firstChild() { return children[0] ?? null; },
    contains: node => children.includes(node),
    replaceChildren() { children.length = 0; },
    insertBefore(node, anchor) {
      node.remove();
      children.splice(anchor ? children.indexOf(anchor) : children.length, 0, node);
    },
  };
  const update = ticketList(grid, ({ id }) => ({
    id,
    get nextSibling() { return children[children.indexOf(this) + 1] ?? null; },
    focus() { doc.activeElement = this; },
    remove() {
      if (doc.activeElement === this) doc.activeElement = null;
      if (grid.contains(this)) children.splice(children.indexOf(this), 1);
    },
    replaceWith(node) { grid.insertBefore(node, this); this.remove(); },
  }));
  const key = item => item.players;
  const a = { id: 'a', players: 2 }, b = { id: 'b', players: 1 };
  update([a, b], key);
  const [first, second] = children;
  second.focus();
  update([{ ...b, players: 3 }, a], key);
  assert.equal(children[1], first);
  assert.notEqual(children[0], second);
  assert.equal(doc.activeElement, children[0]);
  update([], key);
  assert.equal(children.length, 0);
});

test('running games of the other money mode stay listed, after the current mode', () => {
  const games = {
    tables: [{ id: 'a', asset: 'chips' }, { id: 'b', asset: 'usdc' }],
    tournaments: [{ id: 'c', asset: 'chips' }],
  };
  const real = runningGames(games, asset => asset === 'usdc');
  assert.deepEqual(real.tables.map(g => [g.id, g.other]), [['b', false], ['a', true]]);
  assert.deepEqual(real.tournaments.map(g => [g.id, g.other]), [['c', true]]);
  assert.equal(real.other, 2);
  assert.equal(runningGames(games, asset => asset === 'chips').other, 1);
  assert.deepEqual(runningGames(null, () => true), { tables: [], tournaments: [], other: 0 });
});
