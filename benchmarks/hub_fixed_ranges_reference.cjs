
'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { randomUUID } = require('node:crypto');
const reference = process.argv[2];
const { base, secret } = JSON.parse(fs.readFileSync(0, 'utf8'));
const { encodeFixedRangeSnapshot } = require(path.join(reference, 'src/shared/fixedRangeSync.js'));
const { fetchFixedRange } = require(path.join(reference, 'src/shared/fixedRangeClient.js'));
const { createSyncPayloadUploader } = require(path.join(reference, 'src/shared/syncPayload.js'));

const DEVICE = 'fixed-range-fixture';
const OWNER = '00000000-0000-4000-8000-000000000001';
const uploads = createSyncPayloadUploader();
const headers = { authorization: 'Bearer ' + secret, 'content-type': 'application/json',
  'x-token-monitor-fixed-ranges': '1', 'x-token-monitor-response': 'minimal' };
const titleRoute = '/api/sync/titles/' + DEVICE;
const rangesRoute = '/api/fixed-ranges?deviceId=' + DEVICE;
const midnight = new Date();
midnight.setUTCHours(0, 0, 0, 0);
const day = (offset) => new Date(midnight.valueOf() + offset * 86400000).toISOString().slice(0, 10);
const windows = {
  yesterday: { start: day(-1), end: day(-1) },
  week: { start: day(-((midnight.getUTCDay() + 6) % 7)), end: day(0) },
  last7: { start: day(-6), end: day(0) },
  last30: { start: day(-29), end: day(0) }
};
const window = windows.last7;
let clock = Date.now();

async function sent(route, method = 'GET', value) {
  const response = await fetch(base + route, { method, headers, body: value === undefined ? undefined : JSON.stringify(value) });
  return { status: response.status, json: await response.json() };
}

function record(withTitles, count, projectsEnabled = true) {
  return {
    deviceId: DEVICE, updatedAt: new Date(++clock).toISOString(), projectsEnabled,
    periodWindows: { today: { key: day(0), endsAt: day(1) + 'T00:00:00.000Z' }, timeZone: 'UTC' },
    today: { totalTokens: 42, clients: { claude: 42 } },
    nativeRangeWindows: windows,
    nativeRanges: Object.fromEntries(Object.keys(windows).map(name => [name, {
      totalTokens: 42,
      sessions: Object.fromEntries(Array.from({length: count}, (_, i) => [
        'claude:session-' + i, { client: 'claude', sessionId:'session-' + i, totalTokens: 7,
          ...(withTitles ? { title:'Generated title ' + i, preview: 'Generated private preview' } : {}) }
      ])),
      ...(projectsEnabled ? { projects: { fixture: { label: 'Fixture', tokens: 7 } } } : {})
    }]))
  };
}

function pages(summary, generation) {
  const encoded = encodeFixedRangeSnapshot(summary, { maxPageBytes: 575, preserveSessionTitles: true });
  const revision = randomUUID();
  assert.ok(encoded.pages.length > 1);
  return encoded.pages.map((rows, page) => ({
    observedAt: summary.updatedAt, revision, page, rows, sessionTitleSyncGeneration: generation,
    ...(page === 0 ? { ranges: encoded.ranges, totalPages: encoded.pages.length } : {})
  }));
}

async function main() {
  const enable = await sent(titleRoute, 'PUT', { enabled: true, owner: OWNER, claim: true });
  assert.equal(enable.status, 200);
  const generation = enable.json.generation;

  const original = record(true, 3);
  await uploads(fetch, base + '/api/ingest', { headers, summary: original,
    syncSessionTitles: true, sessionTitleSyncGeneration: generation });
  const firstStats = await sent('/api/stats');
  const first = firstStats.json.fixedRangeRevisions[DEVICE];
  assert.equal(typeof first, 'string');
  await uploads(fetch, base + '/api/ingest', { headers, summary: original,
    syncSessionTitles: true, sessionTitleSyncGeneration: generation });
  const duplicateStats = await sent('/api/stats');
  assert.equal(duplicateStats.json.fixedRangeRevisions[DEVICE], first);
  const official = await fetchFixedRange(fetch, base, DEVICE, 'last7', window, headers, first);
  assert.equal(official.totalTokens, 42);
  assert.equal(official.sessions['claude:session-0'].title, 'Generated title 0');
  assert.ok(!JSON.stringify(official).includes('Generated private preview'));
  assert.equal(official.projects.fixture.tokens, 7);
  for (const [name, dates] of Object.entries(windows)) {
    const read = await fetchFixedRange(fetch, base, DEVICE, name, dates, headers, first);
    assert.equal(read.totalTokens, 42);
    assert.equal(Object.keys(read.sessions).length, 3);
  }

  const newer = record(true, 3);
  assert.equal((await sent('/api/ingest', 'POST', { ...newer, nativeRanges: undefined })).status, 200);
  assert.equal((await sent(rangesRoute)).status, 404);
  const staged = pages(newer, generation);
  const incorrectDates = structuredClone(staged[0]);
  incorrectDates.ranges.last7.start = day(-5);
  assert.equal((await sent(rangesRoute, 'PUT', incorrectDates)).status, 400);
  assert.deepEqual(await sent(rangesRoute, 'PUT', staged[0]), { status: 200, json: { complete: false } });
  assert.equal((await sent(rangesRoute)).status, 404);
  assert.equal((await sent(rangesRoute, 'PUT', staged[0])).status, 200);
  const changed = structuredClone(staged[0]);
  changed.rows[0][3].totalTokens += 1;
  assert.equal((await sent(rangesRoute, 'PUT', changed)).status, 409);
  for (const page of staged.slice(1)) {
    const response = await sent(rangesRoute, 'PUT', page);
    assert.equal(response.status, 200);
    assert.equal(response.json.complete, page.page === staged.length - 1);
  }
  const assembled = await fetchFixedRange(fetch, base, DEVICE, 'last7', window, headers, staged[0].revision);
  assert.equal(Object.keys(assembled.sessions).length, 3);
  assert.equal(assembled.sessions['claude:session-2'].title, 'Generated title 2');

  const pending = pages(newer, generation);
  assert.equal((await sent(rangesRoute, 'PUT', pending[0])).json.complete, false);
  assert.equal((await sent(rangesRoute)).json.revision, staged[0].revision);
  assert.equal((await sent(titleRoute, 'PUT', { enabled: false, owner: OWNER })).status, 200);
  assert.equal((await sent(rangesRoute, 'PUT', pending[1])).status, 409);
  assert.equal((await sent(rangesRoute)).status, 404);

  const privateRecord = record(true, 3, false);
  assert.equal((await sent('/api/ingest', 'POST', { ...privateRecord, nativeRanges: undefined })).status, 200);
  assert.equal((await sent(rangesRoute, 'PUT', staged[0])).status, 409);
  const privatePages = pages(privateRecord, generation);
  for (const page of privatePages) {
    assert.equal((await sent(rangesRoute, 'PUT', page)).status, 200);
  }
  const redacted = await fetchFixedRange(fetch, base, DEVICE, 'last7', window, headers, privatePages[0].revision);
  assert.equal(redacted.totalTokens, 42);
  assert.equal(Object.keys(redacted.projects).length, 0);
  assert.ok(!JSON.stringify(redacted).includes('Generated title'));
  assert.equal((await sent('/api/ingest', 'POST', { ...newer, nativeRanges: undefined })).status, 200);
  assert.equal((await sent(rangesRoute, 'PUT', staged[0])).status, 409);
  assert.equal((await sent(rangesRoute)).status, 404);
  assert.equal((await sent('/api/devices/' + DEVICE, 'DELETE')).status, 200);
  assert.equal((await sent(rangesRoute)).status, 404);

  console.log(JSON.stringify({ named_upload: true, official_reader: true,
    staged_invisible: true, identical_retry: true, mismatched_retry: 409,
    stale_observation: 409, revoked_stage: 409,
    session_rows: 3, named_ranges: Object.keys(windows).length, last7_tokens: 42, title_consent: true,
    projects_disabled: true, removed: true }));
}

main().catch(error => { console.error(error); process.exitCode = 1; });
