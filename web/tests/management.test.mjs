import { test } from 'node:test'
import assert from 'node:assert/strict'
import { current } from '../src/api.ts'
import { management, StandError } from '../src/management.ts'

test('local stand uses its own status, authenticates reads and never retries a lost apply', async () => {
  const calls = []
  const secret = 'a'.repeat(64)
  globalThis.location = { hostname: '127.0.0.1' }
  globalThis.fetch = async (path, opts) => {
    calls.push(path)
    if (path === '/api/v1/status') return Response.json({ api_version: 'v1', source: 'manage-local' })
    assert.equal(opts.headers.Authorization, `Bearer ${secret}`)
    assert.equal(opts.redirect, 'error')
    assert.equal(opts.cache, 'no-store')
    assert.equal(opts.mode, 'same-origin')
    if (opts.method === 'POST') {
      assert.equal(opts.body, '{"plan":"one"}')
      throw new Error('lost')
    }
    return new Response('private error', { status: 401 })
  }
  assert.equal((await current()).source, 'manage-local')
  await assert.rejects(management(secret), e => e instanceof StandError && e.status === 401 && !e.message.includes('private'))
  await assert.rejects(management(secret, 'apply', { plan: 'one' }), /lost/)
  globalThis.location.hostname = 'example.invalid'
  await assert.rejects(management(secret), StandError)
  assert.deepEqual(calls, ['/api/v1/status', '/api/v1/management/state', '/api/v1/management/apply'])
})
