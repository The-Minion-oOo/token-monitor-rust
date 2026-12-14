'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');
const {createRequire} = require('node:module');

const [source, persistence] = process.argv.slice(2).map(value => path.resolve(value));
const load = createRequire(path.join(source, 'package.json'));
const esbuild = load('esbuild');
const {Miniflare, convertV4MiniflareOptions} = load('miniflare');
const version = name => JSON.parse(fs.readFileSync(
  path.join(source, 'node_modules', name, 'package.json'), 'utf8')).version;
const secret = process.env.TOKEN_MONITOR_FIXTURE_SECRET || '';

async function main() {
  assert.equal(version('miniflare'), '5.20261023.2-beta');
  assert.equal(version('workerd'), '1.20261023.1');
  const bundled = await esbuild.build({entryPoints: [path.join(source, 'src/index.js')],
    bundle: true, format: 'esm', platform: 'browser', write: false});
  const script = bundled.outputFiles[0].text;
  let port = 0;
  let worker;
  let outbound = 0;
  async function start() {
    worker = new Miniflare(convertV4MiniflareOptions({
      script, modules: true, name: 'token-monitor-hub', compatibilityDate: '2025-05-01',
      durableObjects: {HUB: {className: 'HubDO', useSQLite: true}},
      bindings: {TOKEN_MONITOR_SECRET: secret, TOKEN_MONITOR_SYNC_SESSION_TITLES: 'true', STALE_AFTER_MS: '600000'},
      host: '127.0.0.1', port, cf: false, telemetry: {enabled: false}, logRequests: false,
      resourcePersistencePath: persistence,
      outboundService: () => { outbound++; return new Response(null, {status: 403}); },
    }));
    const address = await worker.ready;
    assert.equal(address.hostname, '127.0.0.1');
    port = Number(address.port);
    console.log(JSON.stringify({event: 'ready', port}));
  }
  try {
    await start();
    for await (const command of readline.createInterface({input: process.stdin})) {
      if (command === 'quit') break;
      assert.equal(command, 'restart');
      await worker.dispose();
      worker = undefined;
      await start();
    }
  } finally {
    process.stdin.pause();
    await worker?.dispose();
  }
  assert.equal(outbound, 0, 'the fixture made an unexpected external request');
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
