#!/usr/bin/env node
'use strict';

const { spawn } = require('node:child_process');
const { createHash } = require('node:crypto');
const { createWriteStream } = require('node:fs');
const { chmod, mkdtemp, readFile, rm } = require('node:fs/promises');
const { constants, tmpdir } = require('node:os');
const { join } = require('node:path');
const { Transform } = require('node:stream');
const { pipeline } = require('node:stream/promises');
const { version } = require('./package.json');

const assets = {
  'darwin-arm64': 'nlh-cli-macos-arm64',
  'darwin-x64': 'nlh-cli-macos-x64',
  'linux-arm64': 'nlh-cli-linux-arm64',
  'linux-x64': 'nlh-cli-linux-x64',
  'win32-x64': 'nlh-cli-windows-x64.exe',
};
const maxBytes = 128 * 1024 * 1024;

function assetFor(platform, arch) {
  const asset = assets[`${platform}-${arch}`];
  if (!asset) throw new Error(`No prebuilt NLH CLI for ${platform}/${arch}.`);
  return asset;
}

function parseChecksums(text) {
  const expected = new Set(Object.values(assets));
  const checksums = new Map();
  for (const line of text.trimEnd().split('\n')) {
    const match = /^([a-f0-9]{64})  (\S+)$/.exec(line);
    if (!match || !expected.delete(match[2])) {
      throw new Error('Invalid NLH release checksum manifest.');
    }
    checksums.set(match[2], match[1]);
  }
  if (expected.size) throw new Error('Incomplete NLH release checksum manifest.');
  return checksums;
}

async function downloadVerified(url, checksum, path, fetchAsset = fetch) {
  const response = await fetchAsset(url, { signal: AbortSignal.timeout(120_000) });
  if (!response.ok || !response.body) {
    throw new Error(`Could not download ${url} (HTTP ${response.status}).`);
  }
  const hash = createHash('sha256');
  let bytes = 0;
  await pipeline(response.body, new Transform({
    transform(chunk, _encoding, callback) {
      bytes += chunk.length;
      if (bytes > maxBytes) return callback(new Error('NLH release asset is too large.'));
      hash.update(chunk);
      callback(null, chunk);
    },
  }), createWriteStream(path, { flags: 'wx', mode: 0o600 }));
  if (hash.digest('hex') !== checksum) {
    throw new Error('SHA-256 mismatch; refusing to execute the downloaded NLH CLI.');
  }
  await chmod(path, 0o700);
}

function run(path, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(path, args, { stdio: 'inherit' });
    // On Windows Ctrl+C goes to the console group; child.kill() would force-kill it.
    const signals = process.platform === 'win32' ? [] : ['SIGINT', 'SIGTERM'];
    const handlers = signals.map((signal) => [signal, () => child.kill(signal)]);
    for (const [signal, handler] of handlers) process.on(signal, handler);
    child.once('error', reject);
    child.once('close', (code, signal) => {
      for (const [name, handler] of handlers) process.off(name, handler);
      resolve(code ?? (128 + (constants.signals[signal] ?? 1)));
    });
  });
}

async function main() {
  const { platform, arch } = process;
  const asset = assetFor(platform, arch);
  const checksums = parseChecksums(await readFile(join(__dirname, 'nlh-cli-SHA256SUMS'), 'utf8'));
  const tag = encodeURIComponent(`v${version}`);
  const url = `https://github.com/NLH-rs/NLH/releases/download/${tag}/${asset}`;
  const dir = await mkdtemp(join(tmpdir(), 'nlh-cli-'));
  try {
    const path = join(dir, asset);
    await downloadVerified(url, checksums.get(asset), path);
    process.exitCode = await run(path, process.argv.slice(2));
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

if (require.main === module) {
  main().catch((error) => {
    console.error(`nlh: ${error.message}`);
    process.exitCode = 1;
  });
}

module.exports = { assetFor, downloadVerified, parseChecksums };
