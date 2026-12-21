import { test } from 'node:test'
import assert from 'node:assert/strict'
import { trials } from '../src/api.ts'
import { InvalidFrame } from '../src/monitoring/contract.ts'
import { choices, parseTrials, visibleRows } from '../src/trials.ts'

const a = 'a'.repeat(64), b = 'b'.repeat(64)
function report() {
  const key = {
    engine: 'nfqws2', engine_version: 'test', dependencies_sha256: 'c'.repeat(64),
    series_source: 'client', path: 'forward', context: {
      campaign: 'morning', environment: 'example', target: 'page.invalid', probe: 'page-v1',
      protocol: 'h3', control_set: 'baseline',
    },
  }
  const pass = { attempt_id: 'p', at_ms: 20, observed: 'h3', headers_ms: 0,
    result: 'pass', reason: 'ok', control: 'ok', exclusion: null }
  const mismatch = { ...pass, attempt_id: 'x', at_ms: 30, observed: 'h2', exclusion: 'protocol_mismatch' }
  const empty = { total: 0, successes: 0, failures: 0, excluded: 0, success_percent: null,
    median_headers_ms: null, last_success_ms: null }
  const revision = (sha, id) => ({ args_sha256: sha, totals: { ...empty },
    series: [{ series_id: id, binding: 'owner_confirmed', attempts: [] }] })
  const first = revision(a, 'first')
  first.series[0].attempts = [pass, mismatch]
  first.totals = { ...empty, total: 2, successes: 1, excluded: 1, success_percent: 100,
    median_headers_ms: 0, last_success_ms: 20 }
  const conditions = [
    { key: { ...key, path: 'output', series_source: 'wsl' }, revisions: [revision(a, 'solo')] },
    { key, revisions: [first, revision(b, 'second')] },
  ]
  return { api_version: 'v1', source: 'internet', run_id: 'current',
    data: { invalid: false, dataset: 'owner', unmatched_attempts: 0, conditions } }
}

test('prefer shared conditions, never fill a missing side, filter only credited successes', () => {
  const data = parseTrials(report(), 'current')
  const [shared, solo] = choices(data, [b, a])
  assert.equal(shared.key.path, 'forward')
  assert.equal(solo.sides[0], undefined)
  assert.equal(choices(data, [b]).length, 1)
  assert.deepEqual(visibleRows(shared, false).map(r => r.attempt_id), ['x', 'p'])
  const filtered = visibleRows(shared, true)
  assert.deepEqual(filtered.map(r => [r.args_sha256, r.series_id, r.attempt_id]), [[a, 'first', 'p']])
  assert.equal(shared.sides[1].totals.total, 2)
})

test('reject old runs, broken totals and unexpected fields before export; allow retry after 503', async t => {
  const response = report()
  assert.throws(() => parseTrials(response, 'new'), InvalidFrame)
  const rev = response.data.conditions[1].revisions[0]
  rev.totals.total++
  assert.throws(() => parseTrials(response, 'current'), InvalidFrame)
  rev.totals.total--
  rev.series[0].attempts[0].extra = 'unexpected'
  assert.throws(() => parseTrials(response, 'current'), InvalidFrame)
  let first = true
  t.mock.method(globalThis, 'fetch', async path => {
    assert.equal(path, '/api/v1/trials')
    return first ? new Response('', { status: 503 }) : Response.json(report())
  })
  const signal = new AbortController().signal
  await assert.rejects(trials('current', signal), /503/)
  first = false
  assert.deepEqual(await trials('current', signal), report().data)
})

test('median and latest success must match credited rows across series', () => {
  const response = report()
  const rev = response.data.conditions[1].revisions[0]
  const pass = rev.series[0].attempts[0]
  rev.series.push({ series_id: 'more', binding: 'owner_confirmed', attempts: [
    { ...pass, attempt_id: 'late', at_ms: 25, headers_ms: 11 },
    { ...pass, attempt_id: 'early', at_ms: 10, headers_ms: 9 },
    { ...pass, attempt_id: 'mid', at_ms: 19, headers_ms: 4 },
  ] })
  Object.assign(rev.totals, { total: 5, successes: 4, median_headers_ms: 6.5, last_success_ms: 25 })
  assert.doesNotThrow(() => parseTrials(response, 'current'))
  rev.totals.median_headers_ms = 99999
  assert.throws(() => parseTrials(response, 'current'), InvalidFrame)
  rev.totals.median_headers_ms = 6.5
  rev.totals.last_success_ms = 30 // excluded protocol mismatch
  assert.throws(() => parseTrials(response, 'current'), InvalidFrame)
})
