import { test } from 'node:test'
import assert from 'node:assert/strict'
import { InvalidFrame, parseSites, sitePollMs } from '../src/monitoring/contract.ts'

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
