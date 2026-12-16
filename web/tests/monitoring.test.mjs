import { test } from 'node:test'
import assert from 'node:assert/strict'
import { reader } from '../src/monitoring/client.ts'
import { combine, Conflict, incidentKey, InvalidFrame, parseLive, streamKey } from '../src/monitoring/contract.ts'
import { columns, elapsed, lastResult, percent, points, rowsFor, service, summary, totals } from '../src/monitoring/display.ts'

const client = { probe_id: 'a', path: 'forward', family: 'v4' }
const other = { ...client, family: 'v6' }
const stamp = { seq: 4, observed_at: 58, received_at: 60 }
const pass = { outcome: 'pass', reason: null }
const raw = { ...pass, duration_ms: null, http_code: 200, ttfb_ms: 0, media_bytes: null }
const sample = { stamp, raw: { service: raw }, assessed: pass }
const counts = { pass: 1, fail: 0, unknown: 0, unsupported: 0, skipped: 0, valid: 1, success_percent: 100 }

// Two probes with the same name; two services with the same check_id. Neither
// array position nor parsing a series name can recover these associations.
function fixture(period = '1h', run_id = 'first') {
  const checks = [
    { series: 'net', service_id: null, capability: 'network', check_id: 'network', probe_kind: 'control_pair', expected_protocol: 'tcp' },
    ...['youtube', 'new_service'].map((service_id, i) => ({
      service_id, series: ['a', 'b'][i], capability: 'api', probe_kind: 'http_request',
      expected_protocol: 'http3', check_id: 'api_quic',
    })),
  ]
  const row = latest => ({
    status: latest ? 'healthy' : 'unknown', recovery_streak: 0, active: null, latest, window: latest ? [latest] : [],
  })
  const streams = [client, other].map((key, i) => ({
    key, revision: 1, freshness: i ? 'unknown' : 'fresh', last: i ? null : stamp,
    series: {
      net: row(i ? null : { ...sample, raw: { controls: [raw, raw] } }),
      a: row(i ? null : sample), b: row(i ? null : sample),
    },
  }))
  const hour = period === '1h'
  const grid = {
    from_s: 0, current_start_s: hour ? 60 : 0, interval_s: hour ? 60 : 600, max_completed: hour ? 60 : 144,
    streams: streams.map(({ key, revision, last }) => {
      const current = last ? counts : null
      const stats = () => ({ completed: hour ? [current] : [], completed_total: hour ? current : null, current })
      return { key, revision, series: { net: stats(), a: stats(), b: stats() } }
    }).reverse(),
  }
  const header = { run_id, snapshot_id: 3, at_s: 60, scenario: 'test', api_version: 'v1', source: 'mock', finished: false }
  return [{ checks }, { streams, accepted_cycles: 4, ignored_cycles: 0, stale_after_s: 90 },
    { active: [], completed: [] }, grid].map(data => ({ ...header, data: JSON.parse(JSON.stringify(data)) }))
}

test('live file cannot change path, source, transport or size independently of its evidence', () => {
  const [, { data: health }, { data: incidents }] = fixture()
  const [stream] = health.streams
  health.streams = [stream]
  stream.key = { probe_id: 'lab_loopback', path: 'loopback', family: 'v4' }
  const { net, a } = stream.series
  const file = { ...sample, raw: { service: { ...raw, observed_protocol: 'http3', media_bytes: 262144 } } }
  const missing = { ...sample, raw: { service: null }, assessed: { outcome: 'unknown', reason: 'missing' } }
  stream.series = { network: net, file_h3: { ...a, latest: file, window: [file] },
    file_h2: { ...a, status: 'unknown', latest: missing, window: [missing] } }
  const live = { mode: 'lab', timestamp: 123, device: null, device_at_s: null, network_error: null,
    transfer: { protocol: 'http3', bytes: 262144, result: 'received', h3: 'OK', h2: null,
      controls: ['OK', 'OK'], attempts: 1, elapsed_ms: 20 } }
  const frame = { source: 'lab', device_source: null, device_at_s: null, api_version: 'v1',
    run_id: 'local', snapshot_id: 1, at_s: 60, data: { live, health, incidents } }
  assert.equal(parseLive(frame), frame)
  for (const change of [
    v => { v.source = 'mock' },
    v => { v.data.health.streams[0].key.path = 'forward' },
    v => { v.data.live.transfer.protocol = 'http2' },
    v => { v.data.live.transfer.bytes++ },
  ]) {
    const changed = structuredClone(frame)
    change(changed)
    assert.throws(() => parseLive(changed), InvalidFrame)
  }
})

function openEvent(replies, series = 'a') {
  const id = { series, stream: { ...client }, opened_seq: 4, revision: 1 }
  const failed = { ...structuredClone(sample), assessed: { outcome: 'fail', reason: 'timeout' } }
  const event = { id, change: { event: 'opened', detail: 'timeout' }, at_s: 60, seq: 4, evidence: [failed] }
  Object.assign(replies[1].data.streams[0].series[series], { active: id, status: 'degraded', latest: failed, window: [failed] })
  replies[2].data.active.push(event)
  return event
}

test('joins by stream key and series, including unknown services and extra fields', () => {
  const replies = fixture()
  replies[1].data.extra = true
  const a = openEvent(replies)
  const b = openEvent(replies, 'b')
  const frame = combine(replies, '1h')
  assert.notEqual(incidentKey(a.id), incidentKey(b.id))
  assert.equal(frame.streams.get(streamKey(client)).incidents.length, 2)
  assert.equal(frame.streams.get(streamKey(other)).incidents.length, 0)
  assert.equal(frame.streams.get(streamKey(client)).buckets.a.current.pass, 1)
  assert.equal(frame.streams.get(streamKey(other)).buckets.a.current, null)
  assert.deepEqual(rowsFor(frame, 'new_service').map(c => c.series), ['net', 'b'])
  assert.equal(service('new_service'), 'new service')
})

test('protocol_mismatch displays assessed, preserves successful HTTP/2 raw and does not fill gaps', () => {
  const replies = fixture()
  const row = replies[1].data.streams[0].series.a
  const mismatch = {
    stamp, raw: { service: { ...raw, observed_protocol: 'http2' } },
    assessed: { outcome: 'unknown', reason: 'protocol_mismatch' },
  }
  const prev = { ...sample, stamp: { seq: 1, observed_at: 2, received_at: 7 } }
  Object.assign(row, { status: 'unknown', window: [prev, mismatch], latest: mismatch })
  const stream = combine(replies, '1h').streams.get(streamKey(client))
  assert.deepEqual(columns(stream).map(v => v?.received_at), [undefined, undefined, undefined, 7, 60])
  assert.equal(points(stream, 'a').get(4).sample.assessed.outcome, 'unknown')
  assert.equal(stream.series.a.latest.raw.service.outcome, 'pass')
  assert.equal(stream.series.a.latest.raw.service.observed_protocol, 'http2')
  assert.match(lastResult(stream.series.a), /Нет оценки: Протокол не совпал/)
  assert.equal(points(stream, 'b').size, 1)
})

test('old revision evidence stays separate; latest after clearing window is historical', () => {
  const replies = fixture()
  const event = openEvent(replies)
  const stream = replies[1].data.streams[0]
  stream.revision = replies[3].data.streams[1].revision = 2
  Object.assign(stream.series.a, { latest: sample, status: 'healthy', active: null, window: [] })
  replies[2].data = {
    active: [], completed: [{ opened: event, closed: { ...event, change: { event: 'superseded', detail: { by: 2 } } } }],
  }
  const current = combine(replies, '1h').streams.get(streamKey(client))
  assert.equal(current.incidents[0].opened.id.revision, 1)
  assert.equal(points(current, 'a').get(4).context, 'Последний замер')
  assert.equal(points(current, 'a').get(4).sample.assessed.outcome, 'pass')
  current.incidents[0].closed.evidence.push({ ...sample, stamp: { ...stamp, seq: 5 } })
  assert.ok(!points(current, 'a').has(5))
})

test('empty, skipped and 0% buckets differ; scenario hours never wrap at midnight', () => {
  const replies = fixture()
  const data = replies[3].data.streams[1].series
  data.a.completed_total = data.a.completed[0] = { ...counts, pass: 0, fail: 1, success_percent: 0 }
  data.b.completed_total = data.b.completed[0] = { ...counts, pass: 0, unknown: 1, skipped: 1, valid: 0, success_percent: null }
  const stream = combine(replies, '1h').streams.get(streamKey(client))
  assert.equal(percent(stream.buckets.a.completed_total), '0%')
  assert.equal(percent(stream.buckets.b.completed_total), 'Нет оценки')
  assert.match(totals(stream.buckets.b.completed[0]), /Без оценки: 1/)
  assert.equal(totals(null), 'Нет замеров')
  assert.equal(percent(null), 'Нет оценки')
  assert.equal(elapsed(172800), '48:00:00')
})

test('invalid HTTP 200: missing, duplicate, foreign or mismatched rows and transitions', () => {
  for (const corrupt of [
    ([c]) => delete c.run_id,
    ([c]) => { c.api_version = 'v2' },
    ([c]) => { c.source = 'live' },
    ([c]) => { c.data.checks[1].service_id = 'new_service' },
    ([c]) => { c.data.checks[1].series = 'b' },
    ([, h]) => { h.data.streams[0].key = other },
    ([, h]) => delete h.data.streams[0].series.net,
    ([, h]) => { h.data.streams[0].series.net.latest.raw.controls.pop() },
    ([, h]) => delete h.data.streams[0].series.a.latest.raw.service.duration_ms,
    ([, h]) => { h.data.streams[0].series.b.window[0].assessed.outcome = 'maybe' },
    ([, h]) => { h.data.streams[0].series.b.status = 'offline' },
    ([,,, g]) => { g.data.streams[0].key = client },
    ([,,, g]) => { g.data.streams[0].revision = 2 },
    ([,,, g]) => { g.data.streams[0].series.foreign = g.data.streams[0].series.b },
    ([,,, g]) => { g.data.streams[1].series.a.completed.length = 0 },
    ([,,, g]) => { g.data.streams[1].series.b.current.success_percent = 101 },
    ([,,, g]) => delete g.data.streams[1].series.a.completed_total,
    ([,, i]) => { i.data.active = [] },
    ([,, i]) => i.data.active.push(i.data.active[0]),
    ([,, i]) => { i.data.active[0].evidence = [] },
    ([,, i]) => { i.data.active[0].id = { ...i.data.active[0].id, stream: other } },
  ]) {
    const replies = fixture()
    openEvent(replies)
    assert.doesNotThrow(() => combine(replies, '1h'))
    corrupt(replies)
    assert.throws(() => combine(replies, '1h'), InvalidFrame, String(corrupt))
  }
  assert.throws(() => combine(fixture('24h'), '1h'), InvalidFrame)
  for (const [field, value] of Object.entries({ at_s: 0, scenario: 'x', snapshot_id: 4, run_id: 'other', finished: true })) {
    const replies = fixture()
    replies[1][field] = value
    assert.throws(() => combine(replies, '1h'), Conflict)
  }
})

function harness(t) {
  const views = []
  const api = reader(v => views.push(v))
  const state = { replies: fixture(), views, api, last: () => views.at(-1), calls: [] }
  t.mock.method(globalThis, 'fetch', async (path, opts) => {
    state.calls.push(path)
    assert.equal(opts.redirect, 'error')
    assert.equal(opts.method ?? 'GET', 'GET')
    const index = ['checks', 'health', 'incidents', 'metrics?window=1h', 'metrics?window=24h'].indexOf(path.slice(8))
    assert.ok(path.startsWith('/api/v1/') && index !== -1)
    const value = state.replies[Math.min(3, index)]
    return typeof value === 'function' ? value(opts.signal) : Response.json(value)
  })
  return state
}

test('one whole-set retry on conflict; exhausted retries keep the last matching run', async t => {
  const h = harness(t)
  const old = h.replies[1]
  h.replies[1] = () => {
    h.replies[1] = old
    return Response.json({ ...old, snapshot_id: 2 })
  }
  await h.api.refresh()
  assert.equal(h.calls.length, 8)
  assert.deepEqual(h.calls.slice(0, 4), h.calls.slice(4))
  assert.ok(!h.calls.some(p => p.includes('24h')))
  const frame = h.last().frame
  assert.equal(frame.snapshot_id, 3)
  h.replies[1].snapshot_id = 4
  await h.api.refresh()
  assert.equal(h.calls.length, 16)
  assert.equal(h.last().frame, frame)
  assert.match(h.last().error, /разным снимкам/)
})

test('503, timeout, disconnection, invalid JSON and partial 200 preserve the old period; retry recovers', async t => {
  const h = harness(t)
  await h.api.refresh()
  const frame = h.last().frame
  for (const fail of [
    () => new Response('untrusted', { status: 503 }),
    () => { throw new DOMException('untrusted', 'TimeoutError') },
    () => { throw new TypeError('untrusted') },
    () => new Response('{'),
    () => Response.json({ ...fixture()[3], data: {} }),
  ]) {
    h.replies[3] = fail
    await h.api.refresh('24h')
    assert.equal(h.last().frame, frame)
    assert.equal(h.last().frame.period, '1h')
    assert.ok(h.last().error && !h.last().error.includes('untrusted'))
  }
  h.replies = fixture('24h')
  await h.api.refresh()
  assert.equal(h.last().error, undefined)
  assert.equal(h.last().frame.period, '24h')
})

test('restart with reused snapshot id drops previous data even if the new set fails', async t => {
  const h = harness(t)
  await h.api.refresh()
  h.replies = fixture('1h', 'second')
  await h.api.refresh()
  assert.equal(h.last().frame.run_id, 'second')
  assert.equal(h.last().frame.snapshot_id, 3)
  assert.equal(h.last().restarted, true)
  h.replies = fixture('1h', 'third')
  h.replies[0] = () => new Response('', { status: 503 })
  await h.api.refresh()
  assert.equal(h.last().frame, undefined)
  assert.match(h.last().error, /503/)
})

test('a late result cannot overwrite a new selection or publish after cancellation', async t => {
  const h = harness(t)
  for (const leave of [false, true]) {
    let release, signal
    const old = fixture()[1]
    h.replies = fixture()
    h.replies[1] = s => new Promise(resolve => { signal = s; release = () => resolve(Response.json(old)) })
    const pending = h.api.refresh('1h')
    h.replies = fixture('24h')
    if (leave) h.api.cancel()
    else await h.api.refresh('24h')
    assert.ok(signal.aborted)
    const count = h.views.length
    release()
    await pending
    assert.equal(h.views.length, count)
    assert.equal(h.last().frame.period, '24h')
  }
})

test('no fetch outside loopback', async t => {
  const h = harness(t)
  globalThis.location = { hostname: 'example.invalid' }
  t.after(() => { delete globalThis.location })
  await h.api.refresh()
  assert.equal(h.calls.length, 0)
  assert.match(h.last().error, /127\.0\.0\.1/)
})

test('a failed HTTP/3 check does not imply a negotiated protocol', () => {
  const replies = fixture()
  Object.assign(replies[0].data.checks[1], { capability: 'video', check_id: 'video_quic', probe_kind: 'media_download' })
  const { evidence: [failed] } = openEvent(replies)
  failed.raw.service = { ...raw, outcome: 'fail', reason: 'stall' }
  failed.assessed.reason = 'stall'
  function lead() {
    const frame = combine(replies, '1h')
    return summary(frame, frame.streams.get(streamKey(client)), 'youtube').slice(1).join(' ')
  }
  assert.match(lead(), /протокол не подтверждён/i)
  failed.raw.service.observed_protocol = 'http3'
  assert.match(lead(), /по HTTP\/3 зависает/)
})

test('reject contradictory percentages, missing and inconsistent closed-interval totals', () => {
  for (const corrupt of [
    b => { b.completed_total.success_percent = 75 },
    b => { b.completed[0].success_percent = 0 },
    b => { b.current.success_percent = 99 },
    b => { b.completed_total = null },
    b => { b.completed = [null] },
    b => { b.completed_total = { ...counts, pass: 2, valid: 2 } },
    b => { b.completed_total = { ...counts, skipped: 1, unknown: 1 } },
  ]) {
    const replies = fixture()
    corrupt(replies[3].data.streams[1].series.a)
    assert.throws(() => combine(replies, '1h'), InvalidFrame, String(corrupt))
  }
})

test('reject contradictions between freshness, latest observation, window and incident', () => {
  for (const corrupt of [
    (s, other) => { other.series.a.status = 'healthy' },
    s => { s.freshness = 'stale' },
    s => { s.series.a.status = 'healthy' },
    s => { s.series.a.recovery_streak = 1 },
    s => { s.series.b.status = 'stale' },
    s => { s.series.b.window[0].assessed = { outcome: 'fail', reason: 'timeout' } },
    s => { s.series.b.window[0].stamp.seq += 1 },
  ]) {
    const replies = fixture()
    openEvent(replies)
    corrupt(...replies[1].data.streams)
    assert.throws(() => combine(replies, '1h'), InvalidFrame, String(corrupt))
  }
})

test('keep the displayed snapshot and retry after a contradictory HTTP 200', async t => {
  const h = harness(t)
  await h.api.refresh()
  const previous = h.last().frame
  h.replies[3].data.streams[1].series.a.completed_total.success_percent = 0
  await h.api.refresh()
  assert.equal(h.last().frame, previous)
  assert.match(h.last().error, /некорректный/)
  h.replies = fixture()
  await h.api.refresh()
  assert.equal(h.last().error, undefined)
})

test('the monitoring reader can finish when AbortSignal.any is absent', async t => {
  const h = harness(t)
  const descriptor = Object.getOwnPropertyDescriptor(AbortSignal, 'any')
  Object.defineProperty(AbortSignal, 'any', { value: undefined, configurable: true })
  t.after(() => {
    if (descriptor) Object.defineProperty(AbortSignal, 'any', descriptor)
    else delete AbortSignal.any
  })
  await h.api.refresh()
  assert.equal(h.last().loading, false)
  assert.equal(h.last().frame.snapshot_id, 3)
})

test('an active incident cannot reach the third recovery pass in a published snapshot', () => {
  const replies = fixture()
  const opened = openEvent(replies)
  const stream = replies[1].data.streams[0]
  opened.evidence[0].raw.service = { ...raw, outcome: 'fail', reason: 'timeout' }
  const row = stream.series.a
  assert.doesNotThrow(() => combine(replies, '1h'))
  for (const n of [1, 2]) {
    const at = 60 + n
    for (const reply of replies) reply.at_s = at
    stream.last = { seq: 4 + n, observed_at: at, received_at: at }
    for (const [key, r] of Object.entries(stream.series)) {
      r.latest = { ...(key === 'net' ? r.latest : sample), stamp: stream.last }
      r.window.push(r.latest)
    }
    row.recovery_streak = n
    assert.doesNotThrow(() => combine(replies, '1h'))
  }
  for (const n of [3, 4, -1, 1.5]) {
    row.recovery_streak = n
    assert.throws(() => combine(replies, '1h'), InvalidFrame, 'recovery_streak=' + n)
  }
})
