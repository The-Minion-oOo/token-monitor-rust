'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const [reference, mode] = process.argv.slice(2);
const { base, secret } = JSON.parse(fs.readFileSync(0, 'utf8'));
const { dailyRangeKeys, decodeFixedRangePeriod } = require(path.join(reference, 'src/shared/fixedRangeSync.js'));
const { fixedRangeUploadPages, fetchFixedRange } = require(path.join(reference, 'src/shared/fixedRangeClient.js'));
const { createSyncPayloadUploader } = require(path.join(reference, 'src/shared/syncPayload.js'));
const { mergePeriods } = require(path.join(reference, 'src/shared/usage.js'));
const { resolveSyncedSessionPeriod } = require(path.join(reference, 'src/electron/syncedFixedPeriod.js'));

const now = Date.now();
const DAY_MS = 86400000;
const date = (stamp) => new Date(stamp).toISOString().slice(0, 10);
const range = { start: date(now - 30 * DAY_MS), end: date(now) };
const stamp = (offset) => new Date(now + offset).toISOString();
const todayEndsAt = date(now + DAY_MS) + 'T00:00:00.000Z';
const current = new Date(now);
const monthEndsAt = new Date(Date.UTC(current.getUTCFullYear(), current.getUTCMonth() + 1, 1)).toISOString();
const days = dailyRangeKeys(range);
const device = 'generated-daily-fixture';
const empty = 'generated-empty-daily-fixture';
const owner = '00000000-0000-4000-8000-000000000001';
const inspect = '/api/fixed-ranges?deviceId=' + device;
const titles = '/api/sync/titles/' + device;
const headers = { authorization: 'Bearer ' + secret, 'content-type': 'application/json',
  'x-token-monitor-fixed-ranges': '1', 'x-token-monitor-response': 'minimal' };

async function send(route, method = 'GET', body) {
  const response = await fetch(base + route, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  return { status: response.status, json: await response.json() };
}

function generated(id, rows, updatedAt) {
  const sessions = Object.fromEntries(Array.from({ length: rows }, (_, index) => ['claude:' + index, {
    client: 'claude', sessionId: String(index), totalTokens: 10, title: 'Shared fixture title',
    preview: 'Generated private preview', lastUsedAt: updatedAt, latestModel: 'generated-model',
    models: { 'generated-model': 10 }
  }]));
  const daily = Object.fromEntries(days.map(day => [day, {
    totalTokens: rows * 10, clients: { claude: rows * 10 }, sessions,
    ...(rows ? { projects: { fixture: { label: 'Fixture', tokens: rows * 10 } } } : {})
  }]));
  return {
    deviceId: id, trackedClients: ['claude'], updatedAt,
    periodWindows: {
      today: { key: range.end, endsAt: todayEndsAt },
      month: { key: range.end.slice(0, 7), endsAt: monthEndsAt }, timeZone: 'UTC'
    },
    today: daily[range.end],
    month: mergePeriods(...days.filter(day => day.startsWith(range.end.slice(0, 7))).map(day => daily[day])),
    allTime: { totalTokens: rows * 310 },
    nativeRangeWindows: { yesterday: { start: days[29], end: days[29] } },
    nativeRanges: { yesterday: daily[days[29]] },
    dailySessionPeriods: daily,
    history: {
      daily: [{ date: range.end, tokens: rows * 10, cost: 0 }],
      dailyTotals: days.map(date => ({ date, tokens: rows * 10, cost: 0 })),
      summary: { activeDays: rows > 0 ? 31 : 0, activeDaysComplete: true }
    }
  };
}

async function namedPeriod(revision, name) {
  const index = await send(inspect);
  assert.equal(index.status, 200);
  assert.equal(index.json.revision, revision);
  assert.deepEqual(Object.keys(index.json.ranges), ['yesterday', 'week', 'last7', 'last30']);
  const entry = index.json.ranges[name];
  const pages = [];
  for (let page = entry.firstPage; page < entry.firstPage + entry.pageCount; page++) {
    const data = await send(inspect + '&revision=' + revision + '&page=' + page);
    assert.equal(data.status, 200);
    pages.push(data.json.rows);
  }
  return { entry, period: decodeFixedRangePeriod(index.json.ranges, pages, name) };
}

async function main() {
  const enabled = await send(titles, 'PUT', { enabled: true, owner, claim: true });
  assert.equal(enabled.status, 200);
  const generation = enabled.json.generation;
  const upload = createSyncPayloadUploader();
  const summary = generated(device, 90, stamp(0));
  let puts = 0;
  let confirmedPuts = 0;
  const traced = async (url, init) => {
    if (init?.method === 'PUT' && new URL(url).pathname === '/api/fixed-ranges') puts++;
    return fetch(url, init);
  };
  for (let count = 0; count < 2; count++) {
    const result = await upload(traced, base + '/api/ingest', {
      summary, headers, syncSessionTitles: true, sessionTitleSyncGeneration: generation
    });
    assert.equal(result.response.status, 200);
    const ack = await result.response.json();
    assert.equal(ack.fixedRanges, 1);
    assert.equal(ack.dailySessionRanges, 1);
    assert.ok(!Object.hasOwn(result.payload, 'dailySessionPeriods'));
    if (count === 0) {
      assert.ok(puts > 0);
      confirmedPuts = puts;
    } else {
      assert.equal(puts, confirmedPuts, 'an identical summary must keep its publication');
    }
  }
  const stats = (await send('/api/stats')).json;
  const revision = stats.fixedRangeRevisions[device];
  const dateIndex = await send(inspect + '&daily=1');
  assert.equal(dateIndex.status, 200);
  assert.equal(dateIndex.json.revision, revision);
  assert.deepEqual(Object.keys(dateIndex.json.ranges), days);
  for (const day of days) {
    assert.equal(dateIndex.json.ranges[day].start, day);
    assert.equal(dateIndex.json.ranges[day].end, day);
  }

  const direct = await fetchFixedRange(fetch, base, device, 'month', range, headers, revision);
  assert.equal(direct.totalTokens, 27900);
  assert.equal(direct.sessions['claude:0'].totalTokens, 310);
  assert.equal(Object.keys(direct.sessions).length, 90);
  assert.equal(direct.sessions['claude:0'].title, 'Shared fixture title');
  assert.ok(!JSON.stringify(direct).includes('Generated private preview'));
  assert.equal(direct.projects.fixture.tokens, 27900);

  if (mode === 'rust') {
    assert.equal(stats.sessionDetailsOmitted.today, 90);
    assert.equal(stats.sessionDetailsOmitted.month, 90);
  }
  const view = await resolveSyncedSessionPeriod('month', stats.devices, stats.fixedRangeRevisions, {
    now: Date.parse(summary.updatedAt),
    read: (id, name, bounds, current) => fetchFixedRange(fetch, base, id, name, bounds, headers, current)
  });
  assert.equal(view.detailsAvailable, true);
  assert.equal(view.period.sessions['claude:0'].sourceDevice.deviceId, device);
  assert.equal(view.period.sessions['claude:0'].totalTokens, current.getUTCDate() * 10);

  const named = await namedPeriod(revision, 'last30');
  assert.equal(named.entry.start, days[1]);
  assert.equal(named.entry.end, days[30]);
  assert.equal(named.period.totalTokens, 27000);
  assert.equal(named.period.sessions['claude:0'].totalTokens, 300);
  assert.equal(named.period.sessions['claude:0'].title, 'Shared fixture title');
  assert.equal(named.period.projects.fixture.tokens, 27000);
  assert.equal((await namedPeriod(revision, 'week')).period.totalTokens,
    (((current.getUTCDay() + 6) % 7) + 1) * 900);

  assert.equal((await send(titles, 'PUT', { enabled: false, owner })).status, 200);
  const fresh = (await send(inspect + '&daily=1')).json.revision;
  assert.notEqual(fresh, revision);
  assert.equal((await send(inspect + '&daily=1&revision=' + revision + '&page=0')).status, 409);
  assert.equal((await send(inspect + '&revision=' + revision + '&page=0')).status, 409);
  const scrubbed = await fetchFixedRange(fetch, base, device, 'month', range, headers, fresh);
  assert.equal(scrubbed.totalTokens, 27900);
  assert.ok(!JSON.stringify(scrubbed).includes('Shared fixture title'));
  const legacyScrubbed = (await namedPeriod(fresh, 'last30')).period;
  assert.equal(legacyScrubbed.totalTokens, 27000);
  assert.ok(!JSON.stringify(legacyScrubbed).includes('Shared fixture title'));

  const replacement = generated(device, 2, stamp(1));
  const { dailySessionPeriods, nativeRanges, nativeRangeWindows, ...inline } = replacement;
  assert.equal((await send('/api/ingest', 'POST', inline)).status, 200);
  const staged = [...fixedRangeUploadPages(replacement)];
  const missing = structuredClone(staged[0]);
  delete missing.ranges[days[0]];
  assert.equal((await send(inspect, 'PUT', missing)).status, 400);
  assert.deepEqual(await send(inspect, 'PUT', staged[0]), { status: 200, json: { complete: false } });
  assert.equal((await send(inspect + '&daily=1')).status, 404);
  assert.equal((await send(inspect)).status, 404);

  const emptySummary = generated(empty, 0, stamp(1));
  const previousPuts = puts;
  await upload(traced, base + '/api/ingest', { summary: emptySummary, headers });
  assert.equal(puts - previousPuts, 1);
  const emptyPath = '/api/fixed-ranges?deviceId=' + empty;
  const emptyIndex = (await send(emptyPath + '&daily=1')).json;
  assert.deepEqual(Object.keys(emptyIndex.ranges), days);
  assert.equal(emptyIndex.ranges[range.start].pageCount, 0);
  assert.equal((await send(emptyPath + '&daily=1&revision=' + emptyIndex.revision + '&page=0')).status, 404);
  const emptyRead = await fetchFixedRange(fetch, base, empty, 'month', range, headers, emptyIndex.revision);
  assert.equal(emptyRead.totalTokens, 0);
  console.log(JSON.stringify({ daily_days: 31, daily_window_tokens: 27900, named_last30_tokens: 27000,
    sessions: 90, tokens_per_daily_window_session: 310, repeated_summary_kept_revision: true,
    title_revocation_kept_totals: true, staged_invisible: true, missing_day_rejected: 400,
    empty_index_pages: 0, old_revision_rejected: 409 }));
}

main().catch(error => { console.error(error); process.exitCode = 1; });
