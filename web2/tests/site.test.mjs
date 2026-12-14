import assert from 'node:assert/strict';
import { readFileSync, readdirSync, existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import vm from 'node:vm';

const dist = fileURLToPath(new URL('../dist/', import.meta.url));
const html = readFileSync(join(dist, 'index.html'), 'utf8');
const base = html.match(/src="\/(club-[\d.]+)\/app.js"/)[1];
const root = join(dist, base);
const read = name => readFileSync(join(root, name), 'utf8');

test('release is self-contained, with versioned entry points and no test tools', () => {
  for (const [, path] of html.matchAll(/(?:href|src)="\/([^"]+)"/g)) {
    assert.ok(path.startsWith(`${base}/`) && existsSync(join(dist, path)), path);
  }
  for (const path of readdirSync(root, { recursive: true })) {
    assert.doesNotMatch(path, /^(tests|tools|node_modules)\//);
    if (!path.endsWith('.js')) continue;
    for (const [, specifier] of read(path).matchAll(/(?:from |import |new URL\()['"](\.[^'"]+)['"]/g)) {
      assert.ok(existsSync(join(root, dirname(path), specifier)), `${path}: ${specifier}`);
    }
  }
});

test('saved themes, language and direction apply before first paint in all 20 locales', () => {
  const codes = readdirSync(join(root, 'locales')).filter(name => name.endsWith('.js')).map(name => name.slice(0, -3));
  assert.equal(codes.length, 20);
  const boot = new vm.Script(read('theme-init.js'));
  for (const code of codes) {
    assert.ok(read('js/core/i18n.js').includes(`code: '${code}'`), code);
    for (const theme of ['light', 'dark']) {
      const documentElement = { dataset: {} };
      const hints = [];
      boot.runInNewContext({
        localStorage: { getItem: key => ({ 'nlh.lang': code, 'nlh.theme': theme })[key] ?? null },
        document: { documentElement, createElement: () => ({}), head: { appendChild: node => hints.push(node.href) } },
      });
      assert.equal(documentElement.lang, code);
      assert.equal(documentElement.dir, ['fa', 'ur'].includes(code) ? 'rtl' : 'ltr');
      assert.equal(documentElement.dataset.theme, theme);
      assert.deepEqual(hints, code === 'en' ? [] : [`/${base}/locales/${code}.js`]);
    }
  }
});
