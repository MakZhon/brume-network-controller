import {
  type Guard, type Value, internetHeader, list, nullable, oneOf, requireValid, shape, uint,
} from './monitoring/contract.ts'

// Rows are also exported to disk: accept only fields in the report contract.
function exact<G extends Record<string, Guard<unknown>>>(fields: G) {
  const valid = shape(fields)
  const size = Object.keys(fields).length
  return (v: unknown): v is Value<typeof valid> => valid(v) && Object.keys(v).length === size
}
const id = (v: unknown): v is string => typeof v === 'string' && /^[a-zA-Z0-9._-]{1,80}$/.test(v)
const sha = (v: unknown): v is string => typeof v === 'string' && /^[a-f0-9]{64}$/.test(v)
const date = (v: unknown): v is number => uint(v) && v <= 8640000000000000
const protocol = oneOf('h2', 'h3', 'http1.1')
const key = exact({
  engine: oneOf('nfqws2'), engine_version: id, dependencies_sha256: sha,
  series_source: oneOf('client', 'router', 'wsl'), path: oneOf('forward', 'output'),
  context: exact({ campaign: id, environment: id, target: id, probe: id, protocol, control_set: id }),
})
const attempt = exact({
  attempt_id: id, at_ms: date, control: oneOf('ok', 'failed', 'unknown'),
  result: oneOf('pass', 'fail', 'skipped'), observed: nullable(protocol),
  headers_ms: nullable((v): v is number => uint(v) && v <= 3600000),
  reason: oneOf('ok', 'timeout', 'reset', 'tls', 'http_status', 'invalid_body', 'interrupted', 'not_started'),
  exclusion: nullable(oneOf('unknown_revision', 'unconfirmed', 'wrong_path', 'control_failed',
    'control_unknown', 'skipped', 'protocol_mismatch')),
})
const series = exact({
  series_id: id, binding: oneOf('owner_confirmed', 'unknown'), attempts: list(attempt),
})
const totals = exact({
  total: uint, successes: uint, failures: uint, excluded: uint,
  success_percent: nullable((v): v is number => typeof v === 'number' && v >= 0 && v <= 100),
  median_headers_ms: nullable((v): v is number => typeof v === 'number' && uint(v * 2) && v <= 3600000),
  last_success_ms: nullable(date),
})
const revision = exact({ args_sha256: sha, series: list(series), totals })
const condition = exact({ key, revisions: list(revision) })
const frame = shape({
  ...internetHeader,
  data: exact({
    invalid: (v): v is boolean => typeof v === 'boolean',
    dataset: nullable(oneOf('demo', 'owner')), unmatched_attempts: uint, conditions: list(condition),
  }),
})
export type Trials = Value<typeof frame>['data']
export type Condition = Value<typeof condition>
export type TrialAttempt = Value<typeof attempt>

export function parseTrials(input: unknown, run: string): Trials {
  requireValid(frame(input) && input.run_id === run)
  const data = input.data
  requireValid(data.dataset ? !data.invalid : !data.conditions.length)
  const seriesIds = new Set<string>(), attemptIds = new Set<string>()
  let unmatched = 0
  for (const { key, revisions } of data.conditions) {
    requireValid(revisions.length && new Set(revisions.map(r => r.args_sha256)).size === revisions.length)
    for (const { series, totals: t } of revisions) {
      requireValid(series.length)
      const times: number[] = []
      let lastSuccess: number | null = null
      let failures = 0, excluded = 0
      for (const s of series) {
        requireValid(!seriesIds.has(s.series_id))
        seriesIds.add(s.series_id)
        for (const a of s.attempts) {
          requireValid(!attemptIds.has(a.attempt_id) && attemptIds.size < 1000)
          attemptIds.add(a.attempt_id)
          requireValid((a.observed !== null || a.headers_ms === null)
            && (a.result === 'skipped') === (a.reason === 'not_started')
            && (a.result !== 'skipped' || a.observed === null)
            && (a.result === 'pass') === (a.reason === 'ok')
            && (a.result !== 'pass' || a.headers_ms !== null))
          if (a.exclusion) {
            excluded++
            if (a.exclusion === 'unknown_revision') unmatched++
          } else {
            requireValid(s.binding === 'owner_confirmed' && a.control === 'ok' && a.result !== 'skipped'
              && (key.series_source === 'client') === (key.path === 'forward')
              && (!a.observed || a.observed === key.context.protocol))
            if (a.result === 'pass') {
              requireValid(a.headers_ms !== null)
              times.push(a.headers_ms)
              lastSuccess = Math.max(lastSuccess ?? 0, a.at_ms)
            } else failures++
          }
        }
      }
      times.sort((a, b) => a - b)
      const passes = times.length
      const mid = Math.floor(passes / 2)
      const median = passes ? (times[Math.floor((passes - 1) / 2)] + times[mid]) / 2 : null
      const n = passes + failures
      requireValid(t.total === n + excluded && t.successes === passes && t.failures === failures && t.excluded === excluded
        && (n ? t.success_percent !== null && Math.abs(t.success_percent - 100 * passes / n) < 1e-9 : t.success_percent === null)
        && t.median_headers_ms === median && t.last_success_ms === lastSuccess)
    }
  }
  requireValid(data.unmatched_attempts === unmatched)
  return data
}

// Keep the union, with shared conditions first. Selection never falls back
// to a different transport or campaign for the missing side.
export function choices(data: Trials, hashes: string[]) {
  const matches = data.conditions.map(condition => ({
    key: condition.key,
    sides: hashes.map(hash => condition.revisions.find(r => r.args_sha256 === hash)),
  })).filter(c => c.sides.some(Boolean))
  return matches.sort((a, b) => Number(b.sides.every(Boolean)) - Number(a.sides.every(Boolean)))
}

export function visibleRows(choice: ReturnType<typeof choices>[number], onlySuccess: boolean) {
  return choice.sides.flatMap(revision => revision?.series.flatMap(s =>
    s.attempts.filter(a => !onlySuccess || (!a.exclusion && a.result === 'pass')).map(a => ({
      args_sha256: revision.args_sha256, series_id: s.series_id, binding: s.binding, ...a,
    }))) ?? []).sort((a, b) => b.at_ms - a.at_ms || a.attempt_id.localeCompare(b.attempt_id))
}
