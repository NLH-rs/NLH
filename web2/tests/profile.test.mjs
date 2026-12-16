import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import test from 'node:test';
import { Emitter } from '../../web/js/core/emitter.js';
import { h } from '../../web/js/core/dom.js';

// The club source overlays shared modules in production. Exercise it without
// rebuilding, supplying only the browser and data boundaries the profile uses.
class Element {
  children = [];
  attrs = {};
  listeners = {};
  hidden = false;
  constructor(tag) { this.tag = tag; }
  append(...nodes) {
    for (const child of nodes) if (child instanceof Element) child.parent = this;
    this.children.push(...nodes);
  }
  replaceChildren() { this.children = []; }
  replaceWith(node) {
    this.parent.children[this.parent.children.indexOf(this)] = node;
    node.parent = this.parent;
  }
  setAttribute(key, value) { this.attrs[key] = value; }
  removeAttribute(key) { delete this.attrs[key]; }
  get id() { return this.attrs.id; }
  get valueAsNumber() { return Number(this.value); }
  get validity() { return { valid: this.value !== '' && Number.isFinite(this.valueAsNumber) }; }
  get textContent() { return this.children.map(node => node instanceof Element ? node.textContent : node).join(''); }
  set textContent(value) { this.children = [value]; }
  addEventListener(type, fn) { this.listeners[type] = fn; }
  focus() { document.activeElement = this; }
  *walk() {
    yield this;
    for (const child of this.children) if (child instanceof Element) yield* child.walk();
  }
}

globalThis.Node = Element;
globalThis.document = { documentElement: { dir: 'ltr' }, createElement: tag => new Element(tag) };
const session = { signedIn: false, id: 'player', name: 'Alice' };
const account = { value: null, changed: new Emitter() };
const assetsChanged = new Emitter();
const room = { web_url: 'https://club.test/', description: '', links: [], theme: {} };
const buildButton = ({ label, ...props }) => h('button', props, label);
let play = false;
let assets = [];
const stubs = {
  'config.js': { API_ORIGIN: 'https://api.test' },
  'api.js': {},
  'format.js': { isOnchain: () => false, fmtPercent: String },
  'i18n.js': { locale: () => 'en', t: (key, values) => [key, ...Object.values(values ?? {})].join(' ') },
  'mode.js': { hasPlay: () => !!assets.length, playMoney: () => play, inMode: id => (id === 'chips') === play, setPlayMoney: value => { play = value; } },
  'prefs.js': { felts: () => [], prefs: {}, prefsChanged: new Emitter(), setPref() {} },
  'players.js': { allNotes: () => [], notesChanged: new Emitter() },
  'router.js': { href: () => '/' },
  'room.js': { room },
  'session.js': { session, sessionChanged: new Emitter() },
  'store.js': { account, allAssets: () => assets, assetsChanged },
  'cards.js': { card: () => h('span') },
  'brand.js': { brandMark: () => h('span'), roomName: () => 'Club' },
  'accent.js': { accentPicker: () => h('span') },
  'button.js': { button: buildButton, iconButton: buildButton },
  'components.js': {
    ...Object.fromEntries(['avatar', 'busy', 'emptyState', 'errorText', 'segmented', 'sk'].map(name => [name, () => h('span')])),
    cardTitle: (_, title) => h('h2', null, title), confirmButton: buildButton,
    copyButton: (copy, label) => Object.assign(h('button', null, label), { copy }),
    skeleton: (title, bones) => h('div', { role: 'status' }, title, bones),
    toggle: ({ onChange }) => Object.assign(h('button', { class: 'toggle' }), { onChange }),
  },
  'icons.js': { icon: () => h('span') },
  'language.js': { languagePicker: () => h('div') },
  'join.js': { joinPanel: () => h('form') },
  'cashier.js': { openDeposit() {} },
  'hands.js': { handRow() {}, handSkeletons() {} },
  'tooltip.js': { infoTip: () => h('button') },
};
let promptBox;
const card = (title, options) => h('section', { class: 'card agents' }, h('h2', null, title), promptBox(options));
stubs['agents.js'] = {
  agentGuestCard: () => card('Guest agent', {}),
  agentsCard: () => ({ el: card('Private agent', { token: 'private-test-key' }), refreshPrompt() {} }),
};
globalThis.profileStubs = stubs;
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL?.includes('/web2/js/')) {
      const name = specifier.split('/').at(-1);
      if (Object.hasOwn(stubs, name)) {
        const source = Object.keys(stubs[name]).map(k => `export const ${k} = globalThis.profileStubs[${JSON.stringify(name)}].${k};`).join('\n');
        return { url: `data:text/javascript,${encodeURIComponent(`// ${name}\n${source}`)}`, shortCircuit: true };
      }
      if (['dom.js', 'agent-prompt.js', 'invitations.js'].includes(name)) {
        return next(new URL(`../../web/js/core/${name}`, import.meta.url).href, context);
      }
    }
    return next(specifier, context);
  },
});
({ promptBox } = await import('../js/ui/play-prompt.js'));
const { mountProfile } = await import('../js/screens/profile.js');
hooks.deregister();
delete globalThis.profileStubs;

const all = (root, key, value) => [...root.walk()].filter(node => node.attrs[key] === value);
const quote = root => all(root, 'class', 'agent-quote')[0];

test('guest agent prompt is visible without an expansion control and updates with assets', () => {
  assets = [{ id: 'usd', kind: 'real', symbol: 'USDC' }, { id: 'chips', kind: 'play', symbol: 'CHIP' }];
  const root = h('main');
  const profile = mountProfile(root);
  assert.ok(quote(root));
  assert.ok(![...root.walk()].filter(node => node.tag === 'details').some(node => [...node.walk()].includes(quote(root))));
  assert.doesNotMatch(quote(root).textContent, /private-test-key/);
  assert.match(quote(root).textContent, /10 USDC/);
  all(root, 'class', 'toggle')[0].onChange(true);
  assert.match(quote(root).textContent, /1000 CHIP/);
  const limit = all(root, 'type', 'number')[0];
  const copy = [...root.walk()].find(node => node.copy);
  limit.value = '0';
  limit.listeners.input();
  assert.equal(copy.disabled, true);
  assert.equal(limit.attrs['aria-errormessage'], all(root, 'class', 'field-error')[0].id);
  limit.value = '2500';
  limit.listeners.input();
  assert.equal(copy.disabled, false);
  assert.match(copy.copy(), /2500 CHIP/);
  profile.destroy();
  play = false;
  assets = [];
});

test('invitation hydrates in place without selecting the agent tab or copying its key', () => {
  session.signedIn = true;
  const root = h('main');
  const profile = mountProfile(root);
  const [agents, invite] = all(root, 'role', 'tab');
  const [privatePanel, invitePanel] = all(root, 'role', 'tabpanel');
  const privateQuote = quote(privatePanel);
  assert.equal(agents.attrs['aria-selected'], 'true');
  assert.equal(invitePanel.hidden, true);
  const keydown = all(root, 'role', 'tablist')[0].listeners.keydown;
  keydown({ key: 'End', preventDefault() {} });
  assert.equal(document.activeElement, invite);
  assert.equal(invite.attrs['aria-selected'], 'true');
  assert.equal(privatePanel.hidden, true);
  assert.equal(all(invitePanel, 'role', 'status').length, 1);
  account.value = { me: { id: session.id, created_at: 0, invite_number: 42 } };
  account.changed.emit(account.value);
  assert.equal(invitePanel.hidden, false);
  const publicQuote = quote(invitePanel);
  assert.match(publicQuote.textContent, /club\.test\/skill\.md\?42/);
  assert.doesNotMatch(publicQuote.textContent, /private-test-key/);
  assert.match(privateQuote.textContent, /private-test-key/);
  const copy = [...invitePanel.walk()].find(node => node.textContent === 'invite.prompt' && node.copy);
  assert.equal(copy.copy(), publicQuote.textContent);
  account.changed.emit(account.value);
  assert.equal(quote(invitePanel), publicQuote);
  agents.listeners.click();
  assert.equal(invitePanel.hidden, true);
  assert.equal(quote(privatePanel), privateQuote);
  document.documentElement.dir = 'rtl';
  keydown({ key: 'ArrowRight', preventDefault() {} });
  assert.equal(document.activeElement, invite);
  assert.equal(quote(invitePanel), publicQuote);
  document.documentElement.dir = 'ltr';
  profile.destroy();
});
