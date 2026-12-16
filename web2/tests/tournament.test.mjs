import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { registerHooks } from 'node:module';
import test from 'node:test';

// Exercise the club source over the shared UI modules without assembling dist.
// Only network/session and the unrelated dialogs/history are replaced.
const club = new URL('../', import.meta.url);
const shared = new URL('../../web/', import.meta.url);
const stubs = `data:text/javascript,${encodeURIComponent(`
  export const feed = {
    use(handler) { this.deliver = handler; return () => { this.deliver = null; }; },
  };
  const changed = { on: () => () => {} };
  export const tournamentFeed = () => feed, assetById = () => null, refreshAccount = () => {};
  export const account = { changed }, sessionChanged = changed, session = {};
  export const serverNow = () => 0, setMeta = () => {}, go = () => {};
  export const href = (...parts) => '/' + parts.join('/');
  export const inviteButton = () => null, openDeposit = () => {}, joinPanel = () => {};
  export const handList = () => ({ el: document.createElement('div'), destroy() {} });
`)}`;
const mock = new Set(['api', 'router', 'session', 'store', 'meta', 'hands', 'invite', 'cashier', 'join']);
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL?.startsWith(club.href) && specifier.startsWith('.')) {
      const url = new URL(specifier, context.parentURL);
      if (url.href.startsWith(`${club.href}js/`)) {
        if (mock.has(url.pathname.split('/').at(-1).slice(0, -3))) return { url: stubs, shortCircuit: true };
        if (!existsSync(url)) return next(new URL(url.href.slice(club.href.length), shared).href, context);
      }
    }
    return next(specifier, context);
  },
});

class Element extends EventTarget {
  ownerDocument = document;
  children = [];
  attrs = new Map();
  dataset = {};
  style = { setProperty() {} };
  classList = {
    toggle: (name, on) => {
      const names = new Set(this.getAttribute('class')?.split(' '));
      if (on) names.add(name);
      else names.delete(name);
      this.setAttribute('class', [...names].join(' '));
    },
  };
  constructor(tag) { super(); this.tag = tag; }
  contains(node) { return !!node && (node === this || this.children.some(child => child instanceof Element && child.contains(node))); }
  append(...nodes) { this.children.push(...nodes); }
  replaceChildren() {
    if (this.contains(document.activeElement) && document.activeElement !== this) document.activeElement = null;
    this.children = [];
  }
  setAttribute(key, value) { this.attrs.set(key, value); }
  removeAttribute(key) { this.attrs.delete(key); }
  getAttribute(key) { return this.attrs.get(key) ?? null; }
  hasAttribute(key) { return this.attrs.has(key); }
  get lastElementChild() { return this.children.filter(child => child instanceof Element).at(-1); }
  get textContent() { return this.children.map(child => child instanceof Element ? child.textContent : child).join(''); }
  set textContent(text) { this.replaceChildren(); this.children.push(text); }
  closest() { return null; }
  focus() { document.activeElement = this; }
  click() { this.focus(); this.dispatchEvent(new Event('click')); }
  matches(selector) {
    if (selector.startsWith('.')) return this.getAttribute('class')?.split(' ').includes(selector.slice(1));
    if (selector.startsWith('#')) return this.getAttribute('id') === selector.slice(1);
    const attr = selector.match(/^\[([\w-]+)(?:="([^"]+)")?\]$/);
    return attr ? this.hasAttribute(attr[1]) && (!attr[2] || this.getAttribute(attr[1]) === attr[2]) : this.tag === selector;
  }
  querySelectorAll(selector) {
    return this.children.filter(child => child instanceof Element).flatMap(child =>
      [...(child.matches(selector) ? [child] : []), ...child.querySelectorAll(selector)]);
  }
  querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
}

globalThis.document = { createElement: tag => new Element(tag), createElementNS: (_, tag) => new Element(tag), addEventListener() {} };
document.documentElement = new Element('html');
globalThis.Node = Element;
globalThis.window = new EventTarget();
globalThis.ResizeObserver = class { observe() {} };
globalThis.getComputedStyle = () => ({ direction: document.documentElement.dir });
Object.defineProperty(globalThis, 'localStorage', { value: { getItem: () => 'en' } });
const { mountTournament } = await import('../js/screens/tournament.js');
const { feed } = await import(stubs);
hooks.deregister();

const entrant = { player: 'a', place: null, stack: 100, table: null };
const state = (tournament = {}) => ({
  id: 'cup', name: 'Club cup', lobby: 'sit-and-go', names: { a: 'Ada', b: 'Ben' },
  tournament: {
    phase: 'registering', entrants: [entrant], standings: [], tables: [], alive: 1, your_table: null,
    config: { max_entrants: 3, min_entrants: 2, starting_stack: 100, entry_fee: 101, fee: 9, level_secs: 60,
      blinds: [[2, 4], [5, 10]], payouts_bps: [5000, 3000, 2000] },
    ...tournament,
  },
});

function mount(context) {
  const root = new Element('div');
  const view = mountTournament(root, { id: 'cup' });
  context.after(() => { view.destroy(); document.activeElement = null; });
  return root;
}

test('loading uses the blind diagram, then keyboard tabs and live updates retain controls', context => {
  const root = mount(context);
  assert.equal(root.querySelectorAll('.sk-structure').length, 1);
  assert.equal(root.querySelectorAll('.blind-step').length, 5);
  feed.deliver(state());
  assert.equal(root.querySelector('.sk-structure'), null);
  const steps = root.querySelectorAll('.blind-step');
  assert.equal(steps.length, 2);
  assert.match(steps[0].textContent, /2 \/ 4/);
  const structure = root.querySelector('#tourney-tab-overview');
  const payouts = root.querySelector('#tourney-tab-payouts');
  const tabs = root.querySelector('[role="tablist"]');
  structure.focus();
  const next = new Event('keydown', { cancelable: true });
  Object.defineProperty(next, 'key', { value: 'ArrowRight' });
  tabs.dispatchEvent(next);
  assert.equal(next.defaultPrevented, true);
  assert.equal(document.activeElement, payouts);
  assert.equal(root.querySelector('#tourney-panel-overview').hidden, true);
  const ledger = root.querySelector('.tourney-payouts');
  assert.match(ledger.textContent, /303/);
  assert.deepEqual(ledger.querySelectorAll('.payout').map(row => row.querySelector('strong').textContent.match(/\d+/)[0]), ['153', '90', '60']);
  feed.deliver(state());
  assert.equal(root.querySelector('.tourney-payouts'), ledger);
  assert.equal(document.activeElement, payouts);

  feed.deliver(state({ phase: 'running', prize_pool: 303, blind_level: { level: 2, small_blind: 5, big_blind: 10 } }));
  structure.click();
  assert.equal(root.querySelectorAll('.blind-step')[1], steps[1]);
  assert.equal(steps[1].getAttribute('aria-current'), 'step');
  const tables = root.querySelector('#tourney-tab-tables');
  tables.click();
  feed.deliver(state({ phase: 'finished', prize_pool: 303 }));
  assert.equal(tables.hidden, true);
  assert.equal(document.activeElement, structure);
  assert.equal(structure.getAttribute('aria-selected'), 'true');
});

test('players preserve their list through tab switches, unchanged pushes, and recovery', context => {
  const root = mount(context);
  feed.deliver(state({ entrants: [] }));
  const players = root.querySelector('#tourney-tab-players');
  players.click();
  assert.match(root.querySelector('.tourney-players').textContent, /Nobody/);
  feed.deliver(state());
  const list = root.querySelector('.players-list');
  const player = list.querySelector('a');
  assert.match(player.textContent, /Ada.*Registered/);
  player.focus();
  feed.deliver(state());
  assert.equal(document.activeElement, player);
  root.querySelector('#tourney-tab-payouts').click();
  players.click();
  assert.equal(list.querySelector('a'), player);
  feed.deliver(state({ entrants: [entrant, { ...entrant, player: 'b', stack: 120 }] }));
  assert.deepEqual(list.querySelectorAll('a').map(link => link.dataset.player), ['b', 'a']);
  feed.deliver(null);
  assert.equal(root.querySelector('.players-list'), null);
  feed.deliver(state());
  assert.equal(root.querySelector('.players-list'), list);
  assert.equal(players.getAttribute('aria-selected'), 'true');
});

test('the payout ledger uses settled ties and the cancellation message, not projected shares', context => {
  const root = mount(context);
  feed.deliver(state({ phase: 'finished', prize_pool: 200, finished_inactive: true,
    standings: [{ player: 'a', place: 1, prize: 100 }, { player: 'b', place: 1, prize: 100 }] }));
  root.querySelector('#tourney-tab-payouts').click();
  assert.deepEqual(root.querySelectorAll('.place-1').map(row => row.querySelector('a').textContent), ['Ada', 'Ben']);
  assert.equal(root.querySelectorAll('.po-share').length, 0);
  feed.deliver(state({ phase: 'cancelled' }));
  assert.equal(root.querySelectorAll('.payout').length, 0);
  assert.match(root.querySelector('#tourney-panel-payouts').textContent, /refund/i);
});
