import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';

const source = name => readFileSync(new URL(`../${name}`, import.meta.url), 'utf8');

function bootFor(pathname) {
  const documentElement = { dataset: {} };
  new vm.Script(source('theme-init.js')).runInNewContext({
    localStorage: { getItem: () => null },
    matchMedia: () => ({ matches: false }),
    location: { pathname },
    document: { documentElement, createElement: () => ({}), head: { appendChild() {} } },
    window: { matchMedia: () => ({ matches: false }) },
  });
  return documentElement.dataset.boot;
}

test('the static shell is chosen from the route before any module loads', () => {
  assert.equal(bootFor('/'), 'cash');
  assert.equal(bootFor('/cash/abc'), 'cash');
  assert.equal(bootFor('/tournaments'), 'tournaments');
  assert.equal(bootFor('/profile'), 'page');
  assert.equal(bootFor('/tournament/5'), 'page');
  assert.equal(bootFor('/tournament/5/table/2'), 'full');
  assert.equal(bootFor('/table/5'), 'full');
  assert.equal(bootFor('/hand/5'), 'full');
});

test('index.html ships the masthead and a lobby skeleton that mirror the mounted app', () => {
  const html = source('index.html');
  assert.match(html, /<nav id="dock"[^>]*>\s*(?:<!--[\s\S]*?-->\s*)?<div class="masthead boot-dock"/);
  assert.equal([...html.matchAll(/class="ticket placeholder"/g)].length, 8);
  for (const part of ['poster', 'catalog-tools', 'network-strip', 'tickets']) assert.ok(html.includes(`class="${part}`) || html.includes(`${part} `), part);
  assert.match(html, /%MODULEPRELOAD%/);
  const css = source('css/loading.css');
  for (const rule of ['.boot-catalog', '.boot-page', 'prefers-reduced-motion']) assert.ok(css.includes(rule), rule);
  assert.doesNotMatch(html, /Loading/);
});
