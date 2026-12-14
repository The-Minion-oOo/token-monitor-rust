'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const [reference] = process.argv.slice(2);
const {base, secret, day, todayEndsAt, monthEndsAt} = JSON.parse(fs.readFileSync(0, 'utf8'));
const {createSyncPayloadUploader} = require(path.join(reference, 'src/shared/syncPayload.js'));
const {summaryForUpload} = require(path.join(reference, 'tests/fixtures/syncUpload.js'));
const headers = {authorization: 'Bearer ' + secret, 'content-type': 'application/json',
  'x-token-monitor-response': 'minimal', 'x-token-monitor-fixed-ranges': '1'};
const key = offset => new Date(Date.parse(day + 'T00:00:00Z') - offset * 86400000).toISOString().slice(0, 10);

function synthetic() {
  const summary = summaryForUpload({days: 1});
  const total = summary.today.totalTokens;
  const projectLabel = 'x'.repeat(100000);
  const monthSessions = Object.fromEntries(Array.from({length: 24}, (_, i) => [
    'codex:month-' + i, {client: 'codex', sessionId: 'month-' + i, totalTokens: 100, projectLabel}
  ]));
  const dates = Array.from({length: 31}, (_, i) => key(30 - i));
  summary.deviceId = 'compact-calendar-fixture';
  summary.hostname = 'Generated compact producer';
  summary.updatedAt = new Date().toISOString();
  summary.projectsEnabled = true;
  summary.periodWindows = {
    today: {key: day, endsAt: todayEndsAt},
    month: {key: day.slice(0, 7), endsAt: monthEndsAt},
  };
  summary.month = {...summary.month, sessions: monthSessions};
  summary.nativeRangeWindows = {yesterday: {start: key(1), end: key(1)}};
  summary.nativeRanges = {yesterday: {totalTokens: 100}};
  summary.dailySessionPeriods = Object.fromEntries(dates.map(date => [
    date, date === day ? summary.today : {totalTokens: 100, clients: {codex: 100}}
  ]));
  // Leave Today out of the detailed rows so recovery must use the compact calendar.
  summary.history.daily = [{date: key(1), tokens: 100, cost: 0}];
  summary.history.dailyTotals = dates.map(date => ({date, tokens: date === day ? total : 100, cost: 0}));
  summary.history.summary = {activeDaysComplete: true, totalTokens: total + 3000};
  return summary;
}

async function jsonRequest(url, method = 'GET', body, send = headers) {
  const response = await fetch(base + url, {method, headers: send,
    body: body === undefined ? undefined : JSON.stringify(body), redirect: 'error'});
  return {status: response.status, result: await response.json()};
}

async function replay() {
  const summary = synthetic();
  const route = '/api/fixed-ranges?deviceId=' + summary.deviceId;
  const scoped = '/api/ingest/compact';
  const attempts = [];
  const rangeAttempts = [];
  const warnings = [];
  let full, compact, before, previous;
  let noPublication;
  let clock = 0;
  const upload = createSyncPayloadUploader({now: () => clock});
  const record = async (url, request) => {
    const parsed = new URL(url);
    if (parsed.pathname === scoped) {
      before = (await jsonRequest(route + '&daily=1')).result;
      previous = (await jsonRequest('/api/devices')).result.devices.find(row => row.deviceId === summary.deviceId);
      compact = JSON.parse(request.body);
    }
    if (parsed.pathname === '/api/fixed-ranges' && rangeAttempts.length === 0) {
      noPublication = await jsonRequest(scoped, 'POST', {
        deviceId: summary.deviceId,
        baseRevision: attempts[0].ack.upload.revision,
        patch: [],
      });
    }
    const response = await fetch(url, {...request, redirect: 'error'});
    if (parsed.pathname.startsWith('/api/fixed-ranges')) {
      const ack = await response.clone().json();
      rangeAttempts.push([parsed.pathname, response.status, ack.complete ?? ack.error]);
    }
    if (parsed.pathname.startsWith('/api/ingest')) {
      const ack = await response.clone().json();
      attempts.push({type: parsed.pathname.split('/').at(-1), status: response.status, ack});
      if (parsed.pathname === '/api/ingest') full = JSON.parse(request.body);
    }
    return response;
  };
  const first = await upload(record, base + '/api/ingest', {summary, headers, logger: warning => warnings.push(warning)});
  assert.equal(first.response.status, 200);
  assert.equal(full.history.dailyTotalsOmitted, 31);
  assert.equal(attempts.length, 2, JSON.stringify({ranges:rangeAttempts, warnings}));
  assert.deepEqual(noPublication, {status: 409, result: {error: 'fixed_range_revision_mismatch'}});
  const [initial, recovery] = attempts;
  assert.equal(initial.type, 'ingest');
  assert.equal(recovery.type, 'compact');
  assert.equal(recovery.status, 200, JSON.stringify(recovery.ack));
  assert.equal(compact.baseRevision, initial.ack.upload.revision);
  assert.equal(recovery.ack.upload, undefined);
  assert.equal(recovery.ack.fixedRangeRevision, before.revision);
  assert.equal(recovery.ack.historyCalendarRetained, undefined);

  const original = (await jsonRequest(route + '&daily=1')).result;
  assert.deepEqual(original, before);
  assert.equal(Object.keys(original.ranges).length, 31);
  const device = (await jsonRequest('/api/devices')).result.devices.find(row => row.deviceId === summary.deviceId);
  assert.equal(device.receivedAt, previous.receivedAt);
  assert.equal(device.updatedAt, previous.updatedAt);
  assert.equal(device.hostname, summary.hostname);
  assert.equal(device.periods.today.totalTokens, summary.today.totalTokens);
  assert.equal(device.history.dailyTotals.length, 31);
  const totals = rows => rows.map(({date, tokens}) => ({date, tokens}));
  assert.deepEqual(totals(device.history.dailyTotals), totals(summary.history.dailyTotals));
  assert.equal(device.history.summary.activeDaysComplete, true);

  const ignored = await jsonRequest(scoped, 'POST', {...compact, patch: [...compact.patch,
    {op: 'replace', path: '/today/totalTokens', value: 42},
    {op: 'replace', path: '/hostname', value: 'Generated ignored name'}]});
  assert.equal(ignored.status, 200);
  const unchanged = (await jsonRequest('/api/devices')).result.devices.find(row => row.deviceId === summary.deviceId);
  assert.equal(unchanged.periods.today.totalTokens, summary.today.totalTokens);
  assert.equal(unchanged.hostname, summary.hostname);
  assert.equal(unchanged.receivedAt, device.receivedAt);

  const stale = await jsonRequest(scoped, 'POST', {...compact, patch: [...compact.patch,
    {op: 'replace', path: '/updatedAt', value: new Date(Date.now() - 60000).toISOString()}]});
  assert.deepEqual(stale, {status: 409, result: {error: 'fixed_range_revision_mismatch'}});
  assert.equal((await jsonRequest(scoped, 'POST', compact, {...headers, authorization: 'Bearer generated-wrong-secret'})).status, 401);

  clock += 15 * 60 * 1000;
  const second = structuredClone(summary);
  second.updatedAt = new Date(Date.parse(summary.updatedAt) + 500).toISOString();
  const follow = await upload(record, base + '/api/ingest', {summary: second, headers});
  assert.equal(follow.response.status, 200);
  assert.equal(attempts.length, 3);
  const later = attempts.at(-1);
  assert.equal(later.type, 'delta');
  assert.equal(later.ack.historyCalendarRetained, true);
  assert.notEqual(later.ack.upload.revision, compact.baseRevision);
  const retained = (await jsonRequest('/api/devices')).result.devices.find(row => row.deviceId === summary.deviceId);
  assert.deepEqual(totals(retained.history.dailyTotals), totals(summary.history.dailyTotals));
  const badBase = await jsonRequest(scoped, 'POST', compact);
  assert.deepEqual(badBase, {status: 409, result: {error: 'upload_baseline_mismatch'}});
  return {responses: attempts.map(({type, status}) => ({type, status})),
    compact_days: 31, calendar_tokens: device.history.dailyTotals.reduce((sum, row) => sum + row.tokens, 0),
    retained_after_delta: true, fixed_revision_preserved: true,
    usage_preserved: true, unpublished_day: noPublication.status,
    stale_observation: stale.status, stale_base: badBase.status};
}

replay().then(result => console.log(JSON.stringify(result))).catch(error => {
  console.error(error);
  process.exitCode = 1;
});
