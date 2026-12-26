// Infer the wire types from the checks applied to untrusted JSON. Unknown fields
// are retained (in particular, they are visible in the raw measurement view).
type Guard<T> = (v: unknown) => v is T
type Value<G> = G extends Guard<infer T> ? T : never
const record = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v)
function shape<G extends Record<string, Guard<unknown>>>(fields: G) {
  const entries = Object.entries(fields)
  return (v: unknown): v is { [K in keyof G]: Value<G[K]> } =>
    record(v) && entries.every(([k, valid]) => valid(v[k]))
}
const text = (v: unknown): v is string => typeof v === 'string' && v.trim().length > 0
const uint = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0
const positive = (v: unknown): v is number => uint(v) && v > 0
const oneOf = <T extends string>(...options: T[]) =>
  (v: unknown): v is T => text(v) && options.some(option => option === v)
const nullable = <T>(valid: Guard<T>) => (v: unknown): v is T | null => v === null || valid(v)
const protocol = (v: unknown): v is string | undefined => v === undefined || text(v)
const list = <T>(valid: Guard<T>) => (v: unknown): v is T[] => Array.isArray(v) && v.every(valid)
const rows = <T>(valid: Guard<T>) => (v: unknown): v is Record<string, T> =>
  record(v) && Object.values(v).every(valid)

export const envelope = shape({
  api_version: oneOf('v1'), source: oneOf('mock'), scenario: text, run_id: text,
  snapshot_id: positive, at_s: uint, finished: (v): v is boolean => typeof v === 'boolean',
})
type Header = Value<typeof envelope>
const check = shape({
  series: text, service_id: nullable(text), check_id: text,
  capability: text, probe_kind: text, expected_protocol: protocol,
})
const key = shape({ probe_id: text, path: oneOf('forward', 'output', 'loopback'), family: oneOf('v4', 'v6') })
const stamp = shape({ seq: positive, observed_at: uint, received_at: uint })
const id = shape({ stream: key, revision: positive, series: text, opened_seq: positive })
const resultFields = shape({
  outcome: oneOf('pass', 'fail', 'unknown', 'unsupported'), reason: nullable(text),
})
const result = (v: unknown): v is Value<typeof resultFields> => resultFields(v)
  && (v.outcome === 'pass' ? v.reason === null : v.reason !== null)
  && (v.outcome !== 'unsupported' || v.reason === 'unsupported_transport')
const rawFields = shape({
  observed_protocol: protocol, http_code: nullable(uint), duration_ms: nullable(uint),
  media_bytes: nullable(uint), ttfb_ms: nullable(uint),
})
const measurement = (v: unknown): v is Value<typeof rawFields> & Value<typeof result> =>
  rawFields(v) && result(v)
const controls = shape({ controls: list(measurement) })
const service = shape({ service: nullable(measurement) })
const raw = (v: unknown): v is Value<typeof controls> | Value<typeof service> =>
  (controls(v) && v.controls.length === 2 && !('service' in v)) || (service(v) && !('controls' in v))
const sample = shape({ stamp, raw, assessed: result })
const samples = (v: unknown): v is Sample[] => list(sample)(v) && v.length <= 5
  && v.every((item, i) => !i || item.stamp.seq > v[i - 1].stamp.seq)
// Mirrors collector::POLICY in M2B.1. The closing pass resets the counter
// before publication. API v1 does not expose a configurable threshold.
export const RECOVERY_PASSES = 3
const row = shape({
  status: oneOf('unknown', 'unsupported', 'stale', 'healthy', 'suspect', 'degraded', 'network_outage'),
  active: nullable(id), recovery_streak: uint, latest: nullable(sample), window: samples,
})
const streamFields = { key, revision: positive }
const health = shape({
  accepted_cycles: uint, ignored_cycles: uint, stale_after_s: positive,
  streams: list(shape({
    ...streamFields, last: nullable(stamp), freshness: oneOf('unknown', 'stale', 'fresh'), series: rows(row),
  })),
})
const transition = { id, seq: positive, at_s: uint, evidence: samples }
const opening = shape({ ...transition, change: shape({ event: oneOf('opened'), detail: text }) })
const recovered = shape({ event: oneOf('recovered') })
const replaced = shape({ event: oneOf('superseded'), detail: shape({ by: positive }) })
const closing = shape({
  ...transition,
  change: (v): v is Value<typeof recovered> | Value<typeof replaced> => recovered(v) || replaced(v),
})
const history = shape({
  active: list(opening), completed: list(shape({ opened: opening, closed: closing })),
})
const counts = shape({
  pass: uint, fail: uint, unknown: uint, unsupported: uint, valid: uint, skipped: uint,
  success_percent: nullable((v): v is number => typeof v === 'number' && v >= 0 && v <= 100),
})
const bucket = nullable((v): v is Counts => counts(v) && v.pass + v.fail === v.valid
  && v.unknown + v.unsupported === v.skipped
  && (v.valid === 0 ? v.success_percent === null
    : v.success_percent !== null && Math.abs(v.success_percent - 100 * v.pass / v.valid) < 1e-9))
const metrics = shape({
  from_s: uint, current_start_s: uint, interval_s: positive, max_completed: positive,
  streams: list(shape({
    ...streamFields, series: rows(shape({ completed: list(bucket), completed_total: bucket, current: bucket })),
  })),
})

export type Period = '1h' | '24h'
export type Check = Value<typeof check>
export type Key = Value<typeof key>
export type Sample = Value<typeof sample>
export type Row = Value<typeof row>
export type Counts = Value<typeof counts>
export type Incident = { opened: Value<typeof opening>; closed?: Value<typeof closing> }
export type Stream = Value<typeof health>['streams'][number] & {
  buckets: Value<typeof metrics>['streams'][number]['series']
  incidents: Incident[]
}
export type Frame = Header & {
  period: Period
  catalog: Map<string, Check>
  streams: Map<string, Stream>
  grid: Pick<Value<typeof metrics>, 'from_s' | 'current_start_s' | 'interval_s'>
  cycles: number
}
export const streamKey = (k: Key) => JSON.stringify([k.probe_id, k.path, k.family])
export const incidentKey = (i: Value<typeof id>) =>
  JSON.stringify([streamKey(i.stream), i.revision, i.series, i.opened_seq])

export class InvalidFrame extends Error {}
export class Conflict extends Error {}
function requireValid(condition: unknown): asserts condition {
  if (!condition) throw new InvalidFrame()
}
function data<T>(response: unknown, valid: Guard<T>) {
  requireValid(record(response) && valid(response.data))
  return response.data
}

// Check the counters behind the graph and its headline, excluding the open interval.
function totalsMatch({ completed, completed_total: total }: Stream['buckets'][string]) {
  let present = false, pass = 0, fail = 0, unknown = 0, unsupported = 0
  for (const b of completed) {
    if (!b) continue
    present = true
    pass += b.pass
    fail += b.fail
    unknown += b.unknown
    unsupported += b.unsupported
  }
  if (!total) return !present
  return present && total.pass === pass && total.fail === fail
    && total.unknown === unknown && total.unsupported === unsupported
}

// Validate the backend's snapshot without running its incident policy in the UI.
function consistentRow(row: Row, stale: boolean, network: boolean) {
  const { active, latest, status, window, recovery_streak } = row
  if (recovery_streak >= RECOVERY_PASSES) return false
  if (!latest) return status === 'unknown'
  if (stale) return status === 'stale' && !window.length && !recovery_streak
  const last = window.at(-1)
  const { outcome, reason } = latest.assessed
  if (last && (last.stamp.seq !== latest.stamp.seq || last.stamp.received_at !== latest.stamp.received_at
    || last.assessed.outcome !== outcome || last.assessed.reason !== reason)) return false
  if (recovery_streak && outcome !== 'pass') return false
  if (outcome === 'unknown' || outcome === 'unsupported') return status === outcome
  if (!active) return status === (outcome === 'pass' ? 'healthy' : 'suspect')
  return (recovery_streak > 0) === (outcome === 'pass')
    && status === (network ? 'network_outage' : 'degraded')
}

// Live pages consume one atomic publication. Do not weaken the mock envelope.
const unknown = shape({
  state: oneOf('unknown'), reason: oneOf('missing', 'unsupported', 'malformed', 'unmeasured', 'denied', 'limit'),
})
const observed = <T>(valid: Guard<T>) => {
  const known = shape({ state: oneOf('known'), value: valid })
  return (v: unknown): v is Value<typeof known> | Value<typeof unknown> => known(v) || unknown(v)
}
const bool = (v: unknown): v is boolean => typeof v === 'boolean'
const summaryFields = {
  version: nullable(oneOf('http/1.0', 'http/1.1', 'h2', 'h3')),
  status: nullable((v): v is number => uint(v) && v >= 100 && v <= 999),
  error: nullable(oneOf('tcp_connect', 'tcp_timeout', 'tls_timeout', 'quic_timeout', 'headers_timeout',
    'body_timeout', 'wrong_name', 'untrusted', 'expired', 'alpn', 'tls_handshake', 'quic_handshake',
    'udp', 'http', 'headers', 'version', 'body', 'socket_mark')),
  headers_ms: nullable(uint),
}
const attempt = shape({
  ...summaryFields,
  requested: oneOf('h2,http/1.1', 'h3'), alpn: nullable(oneOf('http/1.1', 'h2', 'h3')),
  tcp_ms: nullable(uint), tls_ms: nullable(uint), quic_ms: nullable(uint), total_ms: uint,
  prefix_bytes: nullable((v): v is number => uint(v) && v <= 4096),
})
const observationFields = {
  measured_at_ms: positive, dns_ms: uint,
  dns_error: nullable(oneOf('dns_timeout', 'dns_error', 'resolver_unavailable', 'getent_unavailable', 'no_ipv4', 'non_public')),
}
const evidence = oneOf('counter_grew', 'no_delta', 'window_lost')
const skipped = shape({
  state: oneOf('skipped'), reason: oneOf('dns', 'policy_unreadable', 'policy_conflict', 'policy_missing', 'no_listener', 'not_openwrt'),
})
const measured = shape({
  state: oneOf('measured'), tcp: attempt, h3: attempt, tcp_evidence: evidence, h3_evidence: evidence,
})
const engine = (v: unknown): v is undefined | Value<typeof skipped> | Value<typeof measured> =>
  v === undefined || measured(v) || (skipped(v) && !('tcp' in v) && !('h3' in v))
const pageResult = shape({
  engine,
  ...observationFields, finished_at_s: uint,
  cycle: (v): v is number | undefined => v === undefined || positive(v),
  address: nullable((v): v is string => text(v) && /^\d{1,3}(\.\d{1,3}){3}$/.test(v)
    && v.split('.').every(part => Number(part) <= 255)),
  tcp: nullable(attempt), h3: nullable(attempt),
})
const internetHeader = {
  api_version: oneOf('v1'), source: oneOf('internet'), run_id: text,
}
export { type Guard, type Value, shape, uint, nullable, list, oneOf, internetHeader, requireValid }
const siteData = shape({
    compare_output: (v): v is true | undefined => v === true || v === undefined,
    snapshot_id: positive, at_s: uint, interval_s: positive, cycle: uint, running: bool,
    ui_polls_per_minute: (v): v is number | undefined => v === undefined || (uint(v) && v <= 60),
    sites: list(shape({ id: text, label: text, host: text, measurement: nullable(pageResult) })),
})
const siteFrame = shape({ ...internetHeader, data: siteData })
const routerFrame = shape({
  api_version: oneOf('v1'), source: oneOf('openwrt'), run_id: text,
  state: oneOf('disabled', 'error', 'waiting', 'data'), error: nullable(text), data: nullable(siteData),
})
export function parseRouterSites(input: unknown, run: string) {
  requireValid(routerFrame(input) && input.run_id === run)
  requireValid((input.state === 'error') === !!input.error
    && (input.state === 'waiting' || input.state === 'data') === !!input.data)
  if (input.data) {
    validatePages(input.data)
    requireValid((input.state === 'data') === input.data.sites.some(s => s.measurement))
  }
  return input
}
export type SiteFrame = Value<typeof siteFrame>
export type PageAttempt = Value<typeof attempt>
// Older controllers omit the setting. Zero explicitly means manual refresh.
export function sitePollMs(data: SiteFrame['data']): number {
  const rate = data.ui_polls_per_minute ?? 12
  return rate === 0 ? 0 : Math.round(60_000 / rate)
}

export function parseSites(input: unknown): SiteFrame {
  requireValid(siteFrame(input) && !input.data.compare_output)
  validatePages(input.data)
  return input
}
function validatePages(data: SiteFrame['data']) {
  const { sites, interval_s, at_s } = data
  requireValid(sites.length > 0 && sites.length <= (data.compare_output ? 3 : 12) && interval_s >= 60 && interval_s <= 3600
    && new Set(sites.map(s => s.id)).size === sites.length)
  for (const { measurement: m } of sites) {
    if (!m) continue
    requireValid(m.cycle === undefined || m.cycle <= data.cycle)
    requireValid(m.finished_at_s <= at_s && m.measured_at_ms <= 8640000000000000)
    requireValid(!!data.compare_output === !!m.engine)
    if (m.engine) requireValid(m.cycle !== undefined && !!m.dns_error === (m.engine.state === 'skipped' && m.engine.reason === 'dns'))
    if (m.dns_error) {
      requireValid(!m.address && !m.tcp && !m.h3)
      continue
    }
    requireValid(m.address && m.tcp && m.h3 && m.tcp.error !== 'socket_mark' && m.h3.error !== 'socket_mark')
    validatePair(m.tcp, m.h3)
    if (m.engine?.state === 'measured') validatePair(m.engine.tcp, m.engine.h3)
  }
}
function validatePair(tcp: PageAttempt, h3: PageAttempt) {
  requireValid(tcp.requested === 'h2,http/1.1' && h3.requested === 'h3'
    && h3.tcp_ms === null && h3.tls_ms === null && tcp.quic_ms === null
    && tcp.alpn !== 'h3' && (!h3.alpn || h3.alpn === 'h3'))
  for (const a of [tcp, h3]) {
    requireValid((a.status === null) === (a.headers_ms === null)
      && (a.headers_ms === null || a.headers_ms <= a.total_ms)
      && (a.error === null) === (a.prefix_bytes !== null))
    if (a.error === 'socket_mark') requireValid(!a.alpn && !a.status && a.tcp_ms === null && a.quic_ms === null && a.tls_ms === null)
    if (a.error === 'version') continue
    requireValid((a.status === null) === (a.version === null) && (a.error || a.status))
    if (a.version) requireValid(a.requested === 'h3'
      ? a.version === 'h3' && a.alpn === 'h3' && a.quic_ms !== null
      : a.version !== 'h3' && (a.version === 'h2') === (a.alpn === 'h2')
        && a.tcp_ms !== null && a.tls_ms !== null)
  }
}

const brief = shape(summaryFields)
const entry = shape({
  ...observationFields, cycle: positive, tcp: nullable(brief), h3: nullable(brief),
})
const journalFrame = shape({
  ...internetHeader,
  data: shape({ snapshot_id: positive, cycle: uint, sites: list(shape({ id: text, entries: list(entry) })) }),
})
export type Journal = Value<typeof journalFrame>['data']
export type JournalEntry = Value<typeof entry>

function sameAttempt(a: JournalEntry['tcp'], b: PageAttempt | null) {
  if (!a || !b) return a === b
  return a.version === b.version && a.status === b.status && a.error === b.error && a.headers_ms === b.headers_ms
}

export function parseJournal(input: unknown, frame: SiteFrame): Journal {
  requireValid(journalFrame(input) && input.run_id === frame.run_id)
  const data = input.data
  requireValid(data.snapshot_id >= frame.data.snapshot_id && data.cycle >= frame.data.cycle
    && data.sites.length === frame.data.sites.length)
  data.sites.forEach(({ id, entries }, i) => {
    const site = frame.data.sites[i]
    requireValid(id === site.id && entries.length <= 30
      && (entries[0]?.cycle ?? 0) >= (site.measurement?.cycle ?? 0))
    for (const [j, e] of entries.entries()) {
      requireValid(e.cycle <= data.cycle && (!j || e.cycle < entries[j - 1].cycle)
        && e.measured_at_ms <= 8640000000000000)
      // The journal may be newer, but an already published measurement is immutable.
      const m = site.measurement
      if (m && m.cycle === e.cycle) {
        requireValid(e.measured_at_ms === m.measured_at_ms && e.dns_ms === m.dns_ms
          && e.dns_error === m.dns_error && sameAttempt(e.tcp, m.tcp) && sameAttempt(e.h3, m.h3))
      }
      if (e.dns_error) {
        requireValid(!e.tcp && !e.h3)
        continue
      }
      requireValid(e.tcp && e.h3)
      for (const a of [e.tcp, e.h3]) {
        requireValid((a.status === null) === (a.headers_ms === null)
          && (a.status !== null || a.error)
          && (a.error === 'version' || ((a.status === null) === (a.version === null)
            && (!a.version || (a === e.h3) === (a.version === 'h3')))))
      }
    }
  })
  return data
}

const group = shape({
  number: positive, hostlist: bool,
  filters: list(shape({ protocol: oneOf('TCP', 'UDP'), port: nullable((v): v is number => positive(v) && v <= 65535) })),
})
const label = nullable((v): v is string => text(v) && [...v].length <= 80 && !/[\p{Cc}\p{Cf}]/u.test(v))
const copy = shape({
  id: (v): v is string => text(v) && /^[a-zA-Z0-9_-]{1,48}$/.test(v),
  source: oneOf('local'), engine: oneOf('nfqws2'),
  sha256: (v): v is string => text(v) && /^[0-9a-f]{64}$/.test(v),
  parse: oneOf('recognized', 'partial', 'unavailable'), groups: list(group),
  labels: shape({
    engine_version: label,
    worked_on: nullable((v): v is string => text(v) && /^\d{4}-\d\d-\d\d$/.test(v)
      && Number.isFinite(Date.parse(v)) && new Date(v).toISOString().slice(0, 10) === v),
    groups: rows(shape({ service: label, purpose: label })),
  }),
})
const registryFrame = shape({
  ...internetHeader,
  data: shape({ copies: list(copy), warnings: list(oneOf('directory', 'file', 'limit', 'labels')) }),
})
export type Registry = Value<typeof registryFrame>['data']
export type Strategy = Value<typeof copy>
export type Group = Value<typeof group>
export function parseRegistry(input: unknown, run: string): Registry {
  requireValid(registryFrame(input) && input.run_id === run)
  const { copies } = input.data
  requireValid(copies.length <= 16 && new Set(copies.map(c => c.id)).size === copies.length)
  for (const c of copies) {
    requireValid(c.groups.length <= 32 && (c.groups.length === 0) === (c.parse === 'unavailable')
      && c.groups.every((g, i) => g.number === i + 1
        && new Set(g.filters.map(f => f.protocol)).size === g.filters.length)
      && Object.keys(c.labels.groups).every(k => /^[1-9]\d?$/.test(k) && Number(k) <= c.groups.length))
  }
  return input.data
}

const memory = shape({ total_kib: positive, used_kib: uint })
const disk = observed(shape({ partial: bool, groups: list(group) }))
const device = shape({
  source: oneOf('linux', 'openwrt'), model: observed(text), os: observed(text),
  default_route: observed(text), interfaces: observed(list(text)),
  system: shape({
    cpu_percent: observed((v): v is number => uint(v) && v <= 100),
    memory: observed((v): v is Value<typeof memory> => memory(v) && v.used_kib <= v.total_kib),
    uptime_seconds: observed(uint),
  }),
  engine: shape({
    name: oneOf('nfqws2'), state: oneOf('running', 'stopped', 'multiple', 'unknown'),
    processes: observed(list(shape({ pid: positive }))),
  }),
  args: observed(bool), profiles: observed(list(list(oneOf('TCP', 'UDP')))),
  disk: (v): v is Value<typeof disk> | undefined => v === undefined || disk(v),
  listener: observed(bool),
  firewall: shape({
    state: oneOf('unknown', 'present', 'absent'), queue: (v): v is 200 => v === 200,
    backend: observed(text), rules: observed(list(shape({ protocol: oneOf('tcp', 'udp'), packets: uint, bytes: uint }))),
  }),
})
const transfer = shape({
  result: oneOf('received', 'failed', 'budget_expired', 'unknown'),
  protocol: nullable(oneOf('http2', 'http3')), bytes: nullable(positive),
  h3: text, h2: nullable(text), controls: list(text), attempts: positive, elapsed_ms: uint,
})
const liveMode = oneOf('lab', 'openwrt')
const liveFrame = shape({
  api_version: oneOf('v1'), source: liveMode, run_id: text, snapshot_id: positive, at_s: uint,
  device_source: nullable(oneOf('linux', 'openwrt')), device_at_s: nullable(uint),
  data: shape({
    live: shape({
      mode: liveMode, timestamp: uint, device: nullable(device), device_at_s: nullable(uint),
      transfer: nullable(transfer), network_error: nullable(oneOf('not_configured', 'profile_unavailable',
        'invalid_profile', 'invalid_target', 'invalid_ca', 'unsupported_tls', 'unsupported_h3',
        'udp_unavailable', 'interrupted', 'watchdog', 'probe_error')),
    }),
    health, incidents: history,
  }),
})
export type LiveFrame = Value<typeof liveFrame>
export function parseLive(input: unknown): LiveFrame {
  requireValid(liveFrame(input))
  const { live, health: state, incidents } = input.data
  const lab = input.source === 'lab'
  requireValid(input.source === live.mode && state.streams.length === 1
    && input.device_source === (live.device?.source ?? null) && input.device_at_s === live.device_at_s
    && (!lab || !live.device || live.device.source === 'linux')
    && (live.device === null) === (live.device_at_s === null)
    && (live.device_at_s === null || live.device_at_s <= input.at_s))
  const stream = state.streams[0]
  requireValid(stream.key.path === (lab ? 'loopback' : 'output') && stream.key.family === 'v4'
    && stream.key.probe_id === (lab ? 'lab_loopback' : 'router_file')
    && (stream.last === null) === (stream.freshness === 'unknown')
    && Object.keys(stream.series).length === 3)
  const stale = stream.freshness === 'stale'
  const active = new Set(incidents.active.map(e => incidentKey(e.id)))
  requireValid(active.size === incidents.active.length && incidents.active.every(e =>
    e.seq === e.id.opened_seq && e.at_s <= input.at_s))
  if (stream.last) requireValid(stream.last.received_at <= input.at_s &&
    stale === (input.at_s - stream.last.received_at >= state.stale_after_s))
  for (const name of ['network', 'file_h3', 'file_h2']) {
    const r = stream.series[name]
    requireValid(r && consistentRow(r, stale, name === 'network') && r.latest?.stamp.seq === stream.last?.seq)
    if (r.latest) requireValid(('controls' in r.latest.raw) === (name === 'network'))
    if (r.active) requireValid(r.active.series === name && streamKey(r.active.stream) === streamKey(stream.key)
      && r.active.revision === stream.revision && active.delete(incidentKey(r.active)))
  }
  requireValid(!active.size)
  for (const { opened, closed } of incidents.completed) {
    requireValid(incidentKey(opened.id) === incidentKey(closed.id)
      && streamKey(opened.id.stream) === streamKey(stream.key) && Object.hasOwn(stream.series, opened.id.series)
      && closed.change.event === 'recovered' && opened.at_s <= closed.at_s && closed.at_s <= input.at_s)
  }
  const t = live.transfer
  if (t) {
    requireValid(stream.last && !live.network_error && t.controls.length === 2 && t.attempts === (t.h2 === null ? 1 : 2)
      && (t.h2 === null || t.h3 !== 'OK'))
    for (const [series, status] of [['file_h3', t.h3], ['file_h2', t.h2]] as const) {
      const raw = stream.series[series].latest?.raw
      requireValid(raw && 'service' in raw && (raw.service?.outcome === 'pass') === (status === 'OK')
        && (status !== null || !raw.service))
    }
    if (t.result === 'received') {
      requireValid(t.protocol && t.bytes && (t.protocol === 'http3' ? t.h3 === 'OK' && t.h2 === null : t.h2 === 'OK'))
      const raw = stream.series[t.protocol === 'http3' ? 'file_h3' : 'file_h2'].latest?.raw
      requireValid(raw && 'service' in raw && raw.service?.outcome === 'pass'
        && raw.service.observed_protocol === t.protocol && raw.service.media_bytes === t.bytes)
    } else requireValid(t.protocol === null && t.bytes === null && t.h3 !== 'OK' && t.h2 !== 'OK')
  }
  return input
}

export function combine(responses: unknown[], period: Period): Frame {
  requireValid(responses.length === 4 && responses.every(envelope))
  const { api_version, source, run_id, snapshot_id, scenario, at_s, finished } = responses[0]
  if (responses.some(r => r.run_id !== run_id || r.snapshot_id !== snapshot_id
    || r.scenario !== scenario || r.at_s !== at_s || r.finished !== finished)) throw new Conflict()

  const { checks } = data(responses[0], shape({ checks: list(check) }))
  const state = data(responses[1], health)
  const events = data(responses[2], history)
  const grid = data(responses[3], metrics)
  const catalog = new Map(checks.map(c => [c.series, c]))
  const pairs = new Set(checks.map(c => JSON.stringify([c.service_id, c.check_id])))
  requireValid(checks.length > 1 && catalog.size === checks.length && pairs.size === checks.length
    && checks.filter(c => c.service_id === null).length === 1)

  const { from_s, interval_s, current_start_s, max_completed } = grid
  const length = (current_start_s - from_s) / interval_s
  requireValid(interval_s === (period === '1h' ? 60 : 600) && max_completed === (period === '1h' ? 60 : 144)
    && current_start_s === at_s - at_s % interval_s && from_s === Math.max(0, current_start_s - interval_s * max_completed))
  const byKey = new Map(grid.streams.map(s => [streamKey(s.key), s]))
  const streams = new Map<string, Stream>()
  const active = new Set<string>()
  requireValid(byKey.size > 0 && byKey.size === grid.streams.length && byKey.size === state.streams.length)
  const matches = (s: Sample, c: Check) => s.stamp.received_at <= at_s
    && ('controls' in s.raw) === (c.service_id === null)
  for (const stream of state.streams) {
    requireValid(stream.key.path !== 'loopback')
    const k = streamKey(stream.key)
    const stats = byKey.get(k)
    requireValid(!streams.has(k) && stats?.revision === stream.revision
      && Object.keys(stats.series).length === catalog.size && Object.keys(stream.series).length === catalog.size
      && (stream.last === null) === (stream.freshness === 'unknown'))
    const stale = stream.freshness === 'stale'
    if (stream.last) requireValid(stale === (at_s - stream.last.received_at >= state.stale_after_s))
    for (const c of checks) {
      requireValid(Object.hasOwn(stream.series, c.series) && Object.hasOwn(stats.series, c.series))
      const { latest, window, active: current, recovery_streak } = stream.series[c.series]
      requireValid(stats.series[c.series].completed.length === length && window.every(s => matches(s, c)))
      requireValid(totalsMatch(stats.series[c.series]) && consistentRow(stream.series[c.series], stale, c.service_id === null))
      if (latest) {
        requireValid(matches(latest, c) && latest.stamp.seq === stream.last?.seq
          && latest.stamp.received_at === stream.last.received_at)
      } else requireValid(!stream.last && !window.length && !current)
      if (current) {
        requireValid(current.series === c.series && streamKey(current.stream) === k && current.revision === stream.revision)
        active.add(incidentKey(current))
      } else requireValid(!recovery_streak)
    }
    streams.set(k, { ...stream, buckets: stats.series, incidents: [] })
  }
  const seen = new Set<string>()
  function add({ opened, closed }: Incident) {
    const { id } = opened
    const k = incidentKey(id)
    const stream = streams.get(streamKey(id.stream))
    const c = catalog.get(id.series)
    requireValid(stream && c && !seen.has(k) && opened.seq === id.opened_seq && id.revision <= stream.revision)
    for (const event of [opened, closed]) {
      if (event) requireValid(event.at_s <= at_s && event.evidence.length > 0
        && event.evidence.every(s => matches(s, c) && s.stamp.received_at <= event.at_s))
    }
    if (closed) requireValid(k === incidentKey(closed.id) && closed.at_s >= opened.at_s)
    else requireValid(active.delete(k))
    seen.add(k)
    stream.incidents.push({ opened, closed })
  }
  events.active.forEach(opened => add({ opened }))
  events.completed.forEach(add)
  requireValid(!active.size)
  return {
    api_version, source, run_id, snapshot_id, scenario, at_s, finished, period, catalog, streams,
    grid: { from_s, interval_s, current_start_s }, cycles: state.accepted_cycles,
  }
}
