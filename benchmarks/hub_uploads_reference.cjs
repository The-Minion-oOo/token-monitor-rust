'use strict';

const assert = require('node:assert/strict');
const path = require('node:path');

const [reference, address] = process.argv.slice(2);
const base = new URL(address);
assert.equal(base.protocol, 'http:');
assert.equal(base.hostname, '127.0.0.1');
assert.equal(base.pathname, '/');
const ingest = new URL('/api/ingest', base).href;
const delta = ingest + '/delta';
const secret = process.env.TOKEN_MONITOR_FIXTURE_UPLOAD_SECRET;
assert.ok(secret);
const { createSyncPayloadUploader } = require(path.join(reference, 'src/shared/syncPayload.js'));
const { summaryForUpload } = require(path.join(reference, 'tests/fixtures/syncUpload.js'));

const headers = {
    'authorization': 'Bearer ' + secret,
    'content-type': 'application/json',
    'x-token-monitor-response': 'minimal',
};
const uploadHeader = { ...headers, 'x-token-monitor-upload': '1' };

async function post(url, payload, send = headers) {
    const response = await fetch(url, {
        method: 'POST', headers: send, body: JSON.stringify(payload), redirect: 'error',
    });
    return { code: response.status, data: await response.json() };
}

function nextDelta(deviceId, baseRevision, patch) {
    return { deviceId, baseRevision, patch };
}

async function run() {
    const uploader = createSyncPayloadUploader();
    const traffic = [];
    const record = async (target, request) => {
        const started = performance.now();
        const response = await fetch(target, { ...request, redirect: 'error' });
        traffic.push({
            route: new URL(target).pathname, status: response.status,
            request_bytes: Buffer.byteLength(request.body),
            headers_ms: Math.round((performance.now() - started) * 10) / 10,
        });
        return response;
    };
    const send = async (tick) => {
        const result = await uploader(record, ingest, { headers, summary: summaryForUpload({ tick }) });
        assert.equal(result.response.status, 200);
        const ack = await result.response.json();
        assert.equal(ack.ok, true);
        assert.equal(ack.deviceId, 'bandwidth-fixture');
        assert.equal(ack.upload.version, 1);
        assert.equal(typeof ack.upload.revision, 'string');
        assert.ok(ack.upload.revision.length <= 128);
        assert.equal(ack.stats, undefined);
        return ack;
    };
    const first = await send(1);
    const second = await send(2);
    assert.notEqual(first.upload.revision, second.upload.revision);
    assert.deepEqual(traffic.map(({ route, status }) => [route, status]),
        [['/api/ingest', 200], ['/api/ingest/delta', 200]]);

    const legacy = await post(ingest, {
        deviceId: second.deviceId, today: { totalTokens: 200003 },
    });
    assert.equal(legacy.code, 200);
    assert.equal(legacy.data.upload, undefined);
    const third = await send(3);
    assert.deepEqual(traffic.slice(2).map(({ route, status }) => [route, status]),
        [['/api/ingest/delta', 409], ['/api/ingest', 200]]);
    assert.notEqual(second.upload.revision, third.upload.revision);

    const other = await post(delta, nextDelta('other-device', third.upload.revision, []));
    assert.equal(other.code, 409);
    assert.equal(other.data.error, 'upload_baseline_mismatch');

    const positional = await post(delta, [third.deviceId, third.upload.revision, []]);
    assert.equal(positional.code, 400);
    assert.equal(positional.data.error, 'invalid_upload_delta');

    const bad = await post(delta, nextDelta(third.deviceId, third.upload.revision, [
        { op: 'replace', path: '/today/totalTokens', value: 0 },
        { op: 'remove', path: '/generated-missing' },
    ]));
    assert.equal(bad.code, 400);
    assert.equal(bad.data.error, 'invalid_upload_delta');
    const changedId = await post(delta, nextDelta(third.deviceId, third.upload.revision, [
        { op: 'replace', path: '/deviceId', value: 'other-device' },
    ]));
    assert.equal(changedId.code, 400);
    assert.equal(changedId.data.error, 'invalid_upload_delta');

    const corrected = await post(delta, nextDelta(third.deviceId, third.upload.revision, [
        { op: 'replace', path: '/today/totalTokens', value: 0 },
    ]));
    assert.equal(corrected.code, 200);
    assert.notEqual(corrected.data.upload.revision, third.upload.revision);
    const replayed = await post(delta, nextDelta(third.deviceId, third.upload.revision, []));
    assert.equal(replayed.code, 409);

    const unsigned = await post(ingest, { deviceId: 'not-authorized' }, {
        ...uploadHeader, authorization: 'Bearer generated-wrong-secret',
    });
    assert.equal(unsigned.code, 401);

    const oversized = await post(ingest, {
        deviceId: 'large-fixture', generated: 'x'.repeat(2 * 1024 * 1024),
    }, uploadHeader);
    assert.equal(oversized.code, 413);

    return { traffic, wrong_device: other.code, positional_delta: positional.code, invalid_series: bad.code,
        changed_id: changedId.code, corrected: corrected.code, replayed: replayed.code,
        invalid_secret: unsigned.code, oversized: oversized.code };
}

run().then(result => console.log(JSON.stringify(result)), error => {
    console.error(error);
    process.exitCode = 1;
});
