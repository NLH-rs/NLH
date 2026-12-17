'use strict';

const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const { copyFile, mkdir, mkdtemp, readFile, readdir, rm, writeFile } = require('node:fs/promises');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const test = require('node:test');
const { assetFor, downloadVerified, parseChecksums } = require('./launcher.cjs');

const platforms = [
  ['linux', 'x64', 'nlh-cli-linux-x64'],
  ['linux', 'arm64', 'nlh-cli-linux-arm64'],
  ['darwin', 'x64', 'nlh-cli-macos-x64'],
  ['darwin', 'arm64', 'nlh-cli-macos-arm64'],
  ['win32', 'x64', 'nlh-cli-windows-x64.exe'],
];
const digest = (bytes) => createHash('sha256').update(bytes).digest('hex');
const manifest = (checksum) => platforms.map(([, , asset]) => `${checksum}  ${asset}\n`).join('');

test('maps supported platforms and rejects unsupported architectures', () => {
  for (const [platform, arch, asset] of platforms) {
    assert.equal(assetFor(platform, arch), asset);
  }
  assert.throws(() => assetFor('win32', 'arm64'), /No prebuilt/);
});

test('requires exactly one SHA-256 checksum per supported asset', () => {
  const checksum = '0'.repeat(64);
  assert.equal(parseChecksums(manifest(checksum)).size, platforms.length);
  assert.throws(() => parseChecksums(`${checksum}  nlh-cli-linux-x64\n`), /Incomplete/);
  assert.throws(() => parseChecksums(manifest(checksum).repeat(2)), /Invalid/);
  assert.throws(() => parseChecksums(manifest('invalid')), /Invalid/);
});

test('rejects unavailable release assets and verifies downloaded bytes', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'nlh-launcher-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const url = 'https://example.test/v1.2.3/nlh-cli-linux-x64';
  const path = join(dir, 'binary');
  const bytes = Buffer.from([0xde, 0xad, 0xbe, 0xef]);
  await assert.rejects(downloadVerified(url, digest(bytes), path, async () => (
    new Response(null, { status: 404 })
  )), /HTTP 404/);
  await downloadVerified(url, digest(bytes), path, async () => new Response(bytes));
  assert.deepEqual(await readFile(path), bytes);
});

test('uses a pinned URL, forwards arguments and exit status, and never runs mismatched bytes', {
  skip: process.platform !== 'darwin' && process.platform !== 'linux',
}, async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'nlh-launcher-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const launcher = join(dir, 'launcher.cjs');
  const temp = join(dir, 'tmp');
  const mock = join(dir, 'mock-fetch.cjs');
  const checksums = join(dir, 'nlh-cli-SHA256SUMS');
  const binary = '#!/bin/sh\nprintf "%s\\n" "$@"\nexit 23\n';
  const asset = assetFor(process.platform, process.arch);
  await mkdir(temp);
  await copyFile(join(__dirname, 'launcher.cjs'), launcher);
  await writeFile(join(dir, 'package.json'), JSON.stringify({ version: '1.2.3' }));
  await writeFile(mock, `
    globalThis.fetch = async (url) => {
      require('node:assert/strict').equal(url,
        'https://github.com/NLH-rs/NLH/releases/download/v1.2.3/${asset}');
      return new Response(${JSON.stringify(binary)});
    };
  `);
  const invoke = () => spawnSync(process.execPath, [
    '--require', mock, launcher, 'agent', '--name', 'space and $shell metacharacters',
  ], { encoding: 'utf8', env: { ...process.env, TMPDIR: temp } });

  await writeFile(checksums, manifest(digest(binary)));
  const good = invoke();
  assert.equal(good.status, 23, good.stderr);
  assert.equal(good.stdout, 'agent\n--name\nspace and $shell metacharacters\n');
  assert.deepEqual(await readdir(temp), []);

  await writeFile(checksums, manifest(digest('different bytes')));
  const bad = invoke();
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /SHA-256 mismatch/);
  assert.equal(bad.stdout, '');
  assert.deepEqual(await readdir(temp), []);
});
