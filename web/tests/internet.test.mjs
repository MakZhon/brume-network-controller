import { test } from 'node:test'
import assert from 'node:assert/strict'
import { InvalidFrame, parseJournal, parseRegistry, parseRouterSites, parseSites, sitePollMs } from '../src/monitoring/contract.ts'
import { siteHistory, strategies } from '../src/api.ts'
import { compare, headers, deviceFreshness, highlightStatus } from '../src/internet.ts'

export function sites() {
  const tcp = { requested: 'h2,http/1.1', alpn: 'h2', version: 'h2', status: 200, error: null,
    tcp_ms: 10, tls_ms: 20, quic_ms: null, headers_ms: 45, total_ms: 48, prefix_bytes: 4096 }
  const h3 = { requested: 'h3', alpn: null, version: null, status: null, error: 'quic_timeout',
    tcp_ms: null, tls_ms: null, quic_ms: null, headers_ms: null, total_ms: 10000, prefix_bytes: null }
  const measurement = { measured_at_ms: 1700000000000, finished_at_s: 10, dns_ms: 12, dns_error: null,
    address: '203.0.113.1', tcp, h3 }
  return {
    api_version: 'v1', source: 'internet', run_id: 'local', data: {
      snapshot_id: 14, interval_s: 60, at_s: 12, cycle: 1, running: false, sites: [
        { id: 'one', label: 'YouTube', host: 'one.invalid', measurement },
        { id: 'two', label: 'Discord', host: 'two.invalid', measurement: {
          ...measurement, dns_error: 'dns_timeout', address: null, tcp: null, h3: null,
        } },
      ],
    },
  }
}

test('page observations keep H2 status separate from H3 timeout and skip both on DNS failure', () => {
  const frame = sites()
  assert.equal(parseSites(frame), frame)
  for (const edit of [
    v => { v.source = 'lab' },
    v => { v.data.sites[0].measurement.h3.tls_ms = 8 },
    v => { v.data.sites[0].measurement.tcp.version = 'h3' },
    v => { v.data.sites[1].measurement.tcp = v.data.sites[0].measurement.tcp },
  ]) {
    const changed = structuredClone(frame)
    edit(changed)
    assert.throws(() => parseSites(changed), InvalidFrame)
  }
})

test('router pages require matching run and distinguish source errors from data', () => {
  const frame = { ...sites(), source: 'openwrt', state: 'data', error: null }
  assert.equal(parseRouterSites(frame, 'local'), frame)
  assert.throws(() => parseRouterSites(frame, 'other'), InvalidFrame)
  assert.throws(() => parseRouterSites({ ...frame, state: 'waiting' }, 'local'), InvalidFrame)
  assert.throws(() => parseRouterSites({ ...frame, error: 'no_roots' }, 'local'), InvalidFrame)
  assert.equal(parseRouterSites({ ...frame, data: null, state: 'error', error: 'no_roots' }, 'local').error, 'no_roots')
})

test('site polling is optional, bounded and independent of the measurement interval', () => {
  const frame = sites()
  assert.equal(sitePollMs(parseSites(frame).data), 5000)
  for (const [rate, delay] of [[0, 0], [1, 60000], [6, 10000], [7, 8571], [60, 1000]]) {
    const data = { ...frame.data, ui_polls_per_minute: rate, interval_s: 120 }
    assert.equal(sitePollMs(parseSites({ ...frame, data }).data), delay)
  }
  for (const rate of [-1, 0.5, 61, null, '12']) {
    const data = { ...frame.data, ui_polls_per_minute: rate }
    assert.throws(() => parseSites({ ...frame, data }), InvalidFrame)
  }
})

test('journal counts final headers per transport, not DNS skips, and rejects mixed runs', () => {
  const frame = sites()
  const [page, dns] = frame.data.sites.map(s => s.measurement)
  const reply = { ...frame, data: { snapshot_id: 17, cycle: 3, sites: [
    { id: 'one', entries: [
      { ...page, cycle: 3, tcp: { ...page.tcp, status: 403, error: 'body_timeout' },
        h3: { version: 'h3', status: 429, headers_ms: 20, error: null } },
      { ...dns, cycle: 2 }, { ...page, cycle: 1 },
    ] },
    { id: 'two', entries: [{ ...dns, cycle: 1 }] },
  ] } }
  const [one, two] = parseJournal(reply, frame).sites
  assert.equal(headers(one.entries, 'tcp'), '2 из 2')
  assert.equal(headers(one.entries, 'h3'), '1 из 2')
  assert.equal(headers(two.entries, 'tcp'), 'Нет данных')
  assert.throws(() => parseJournal({ ...reply, run_id: 'old' }, frame), InvalidFrame)
  one.entries[1].cycle = 3
  assert.throws(() => parseJournal(reply, frame), InvalidFrame)
})

test('manual metadata differences do not become differences in group filters', () => {
  const a = { id: 'v1', sha256: 'a'.repeat(64), source: 'local', engine: 'nfqws2', parse: 'recognized',
    groups: [{ number: 1, filters: [{ protocol: 'TCP', port: 443 }], hostlist: true }],
    labels: { worked_on: '2026-12-16', engine_version: null, groups: {} } }
  const b = { ...structuredClone(a), id: 'v2', sha256: 'b'.repeat(64) }
  b.labels.worked_on = null
  const reply = { ...sites(), data: { copies: [a, b], warnings: [] } }
  assert.throws(() => parseRegistry(reply, 'old'), InvalidFrame)
  parseRegistry(reply, 'local')
  assert.equal(compare(a, b).fields.length, 0)
  assert.equal(compare(a, b).labels.length, 1)
  b.groups[0].hostlist = false
  b.groups.push({ number: 2, filters: [{ protocol: 'UDP', port: 443 }], hostlist: false })
  assert.deepEqual(compare(a, b).fields.map(d => d.field), ['Группа 1 · hostlist', 'Группа 2 · добавлена'])
  assert.equal(compare(b, a).fields[1].field, 'Группа 2 · исчезла')
})

test('registry and history work without AbortSignal.any and still cancel reads', async t => {
  const descriptor = Object.getOwnPropertyDescriptor(AbortSignal, 'any')
  Object.defineProperty(AbortSignal, 'any', { value: undefined, configurable: true })
  t.after(() => {
    if (descriptor) Object.defineProperty(AbortSignal, 'any', descriptor)
    else delete AbortSignal.any
  })
  const frame = sites()
  const registry = { copies: [], warnings: [] }
  const journal = { snapshot_id: 14, cycle: 1, sites: frame.data.sites.map(s =>
    ({ id: s.id, entries: [{ ...s.measurement, cycle: 1 }] })) }
  let pending = false
  t.mock.method(globalThis, 'fetch', async (url, { signal }) => {
    if (pending) return new Promise((_, reject) => {
      signal.addEventListener('abort', () => reject(signal.reason), { once: true })
    })
    return Response.json({ ...frame, data: url.endsWith('/strategies') ? registry : journal })
  })
  const owner = new AbortController()
  assert.deepEqual(await strategies(frame.run_id, owner.signal), registry)
  assert.deepEqual(await siteHistory(frame, owner.signal), journal)
  pending = true
  const read = siteHistory(frame, owner.signal)
  owner.abort()
  await assert.rejects(read, { name: 'AbortError' })
  await assert.rejects(strategies(frame.run_id, owner.signal), { name: 'AbortError' })
})

test('the same site and cycle must agree across status and journal, even after a newer cycle', () => {
  const frame = sites()
  for (const s of frame.data.sites) s.measurement.cycle = 1
  const reply = { ...frame, data: { snapshot_id: 16, cycle: 2, sites: frame.data.sites.map(s =>
    ({ id: s.id, entries: [structuredClone(s.measurement)] })) } }
  const [page, dns] = reply.data.sites
  const newer = structuredClone(page.entries[0])
  newer.cycle = 2
  newer.tcp.status = 429
  page.entries.unshift(newer)
  assert.doesNotThrow(() => parseJournal(reply, frame))
  page.entries[1].tcp.status = 429
  assert.throws(() => parseJournal(reply, frame), InvalidFrame)
  page.entries[1].tcp.status = 200
  dns.entries[0].dns_error = 'no_ipv4'
  assert.throws(() => parseJournal(reply, frame), InvalidFrame)
})

test('device freshness accounts for missed updates and failed API reads', () => {
  assert.deepEqual(deviceFreshness(9, 5, 10999, false), { age: 14, stale: false })
  assert.deepEqual(deviceFreshness(9, 5, 11000, false), { age: 15, stale: true })
  assert.deepEqual(deviceFreshness(5, 5, 50, true), { age: 0, stale: true })
  assert.deepEqual(deviceFreshness(6, 5, 0, false), { age: 1, stale: false })
  assert.equal(deviceFreshness(0, null, 0, false).stale, true)
})

test('headers alone stay visible but do not highlight a failed GET', () => {
  const { tcp } = sites().data.sites[0].measurement
  assert.equal(highlightStatus(tcp, false), true)
  assert.equal(highlightStatus(tcp, true), false)
  for (const error of ['body_timeout', 'body', 'version']) {
    assert.equal(highlightStatus({ ...tcp, error, prefix_bytes: null }, false), false)
  }
  assert.equal(highlightStatus({ ...tcp, status: 403 }, false), false)
})

test('paired OUTPUT is opt-in and never swaps transport, DNS skip or unknown evidence', () => {
  const frame = { ...sites(), source: 'openwrt', state: 'data', error: null }
  const [row, dns] = frame.data.sites.map(s => s.measurement)
  frame.data.compare_output = true
  row.cycle = dns.cycle = 1
  row.engine = { state: 'measured', tcp: { ...row.tcp, error: 'body_timeout', prefix_bytes: null },
    h3: { ...row.h3 }, tcp_evidence: 'counter_grew', h3_evidence: 'window_lost' }
  dns.engine = { state: 'skipped', reason: 'dns' }
  assert.equal(parseRouterSites(frame, 'local'), frame)
  assert.equal(highlightStatus(row.engine.tcp, false), false)
  for (const edit of [
    (r, d) => { d.engine = r.engine },
    r => { r.engine.tcp_evidence = 'verified' },
    r => { r.engine.tcp = r.h3 },
    r => { delete r.engine },
    r => { delete r.cycle },
    r => { r.engine = { state: 'skipped', reason: 'dns' } },
    r => { r.engine.tcp.error = 'socket_mark' },
  ]) {
    const copy = structuredClone(frame)
    edit(...copy.data.sites.map(s => s.measurement))
    assert.throws(() => parseRouterSites(copy, 'local'), InvalidFrame)
  }
  row.engine = { state: 'skipped', reason: 'policy_missing' }
  assert.equal(parseRouterSites(frame, 'local'), frame)
  delete frame.data.compare_output
  assert.throws(() => parseRouterSites(frame, 'local'), InvalidFrame)
})
