import { test } from 'node:test'
import assert from 'node:assert/strict'
import { display, uptime, value } from '../src/display.ts'
import { loadStatus } from '../src/api.ts'

test('zero is a measurement; absent or invalid data never becomes zero', () => {
  const missing = { state: 'unknown', reason: 'missing' }
  assert.equal(value(missing), undefined)
  assert.equal(display(missing), 'Нет команды')
  assert.equal(display({ state: 'unknown', reason: 'malformed' }, uptime), 'Ошибка разбора')
  assert.equal(display({ state: 'known', value: 0 }, uptime), '0 д 0 ч 0 мин')
  assert.equal(uptime(90061), '1 д 1 ч 1 мин')
})

function stoppedSnapshot() {
  const missing = { state: 'unknown', reason: 'missing' }
  const unmeasured = { state: 'unknown', reason: 'unmeasured' }
  return {
    api_version: 'v1', scenario: 'stopped', source: 'mock', freshness: 'fixture', timestamp: 123,
    data: {
      engines: [{
        name: 'nfqws2', state: 'stopped', processes: { state: 'known', value: [] },
        version: missing, lua_version: missing, active_queue: unmeasured, last_exit: unmeasured,
      }],
      system: {
        platform: missing, cpu_percent: { state: 'known', value: 0 },
        memory: { state: 'known', value: { total_kib: 8, used_kib: 0 } }, uptime_seconds: missing,
      },
      firewall: { state: 'unknown', backend: missing, queue: 200, rules: missing },
      playback: unmeasured,
      history: [],
    },
  }
}

test('only same-origin read requests; incompatible snapshots are rejected', async t => {
  const reply = stoppedSnapshot()
  t.mock.method(globalThis, 'fetch', async (url, opts) => {
    assert.equal(url, '/api/v1/status?scenario=stopped')
    assert.equal(opts.method ?? 'GET', 'GET')
    assert.equal(opts.redirect, 'error')
    return Response.json(reply)
  })
  assert.deepEqual(await loadStatus('stopped'), reply)
  reply.source = 'other'
  await assert.rejects(loadStatus('stopped'), /mock/)
  reply.source = 'mock'
  reply.scenario = 'running'
  await assert.rejects(loadStatus('stopped'), /mock/)
  reply.scenario = 'stopped'
  reply.data.playback = { state: 'known', value: true }
  await assert.rejects(loadStatus('stopped'), /mock/)
})

test('incomplete HTTP 200 responses are rejected before rendering', async t => {
  let reply
  t.mock.method(globalThis, 'fetch', async () => Response.json(reply))
  for (const breakData of [
    d => delete d.system.memory,
    d => delete d.system.cpu_percent,
    d => delete d.engines[0].active_queue,
    d => { d.system.platform = { state: 'known', value: {} } },
    d => { d.system.memory.value.total_kib = 0 },
    d => { d.engines[0].processes.value = [{ pid: 7, argv: [42] }] },
    d => { d.firewall.rules = { state: 'known', value: [{}] } },
    d => { d.history = [null] },
    d => { d.playback = { state: 'unknown' } },
  ]) {
    reply = stoppedSnapshot()
    breakData(reply.data)
    await assert.rejects(loadStatus('stopped'), /mock/, String(breakData))
  }
})

test('pages opened outside 127.0.0.1 do not issue API requests', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', () => assert.fail('unexpected request'))
  globalThis.location = { hostname: 'example.invalid' }
  t.after(() => { delete globalThis.location })
  await assert.rejects(loadStatus('running'), /127\.0\.0\.1/)
  assert.equal(fetch.mock.callCount(), 0)
})

test('HTTP errors are surfaced without forwarding the response body', async t => {
  t.mock.method(globalThis, 'fetch', async () => new Response('untrusted', { status: 503 }))
  await assert.rejects(loadStatus('running'), { message: 'API: HTTP 503' })
})
