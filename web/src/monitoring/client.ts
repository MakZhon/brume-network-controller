import { combine, Conflict, envelope, InvalidFrame, type Frame, type Period } from './contract.ts'

export type View = { frame?: Frame; requested: Period; loading: boolean; error?: string; restarted?: boolean }
class ApiError extends Error {}

async function get(path: string, signal: AbortSignal) {
  const response = await fetch(`/api/v1/${path}`, { signal, redirect: 'error', cache: 'no-store' })
  if (!response.ok) throw new ApiError(`API мониторинга: HTTP ${response.status}.`)
  const value: unknown = await response.json()
  if (!envelope(value)) throw new InvalidFrame()
  return value
}

function message(e: unknown) {
  if (e instanceof ApiError) return e.message
  if (e instanceof Conflict) return 'Ответы API относятся к разным снимкам.'
  if (e instanceof InvalidFrame || e instanceof SyntaxError) return 'API вернул неполный или некорректный снимок.'
  if (e instanceof DOMException && e.name === 'TimeoutError') return 'Превышено время ожидания API.'
  return 'Нет связи с локальным API мониторинга.'
}

// Each request owns its cancellation token. Even a transport that ignores
// abort cannot publish over a newer manual refresh or period selection.
export function reader(publish: (view: View) => void) {
  let pending: AbortController | undefined
  let frame: Frame | undefined
  let requested: Period = '1h'
  let error: string | undefined
  function cancel() {
    pending?.abort()
    pending = undefined
  }
  async function refresh(period = requested) {
    cancel()
    requested = period
    const request = new AbortController()
    pending = request
    publish({ frame, requested, loading: true, error })
    // Both attempts share one deadline, including on browsers without AbortSignal.any.
    const signal = request.signal
    const deadline = setTimeout(() => request.abort(), 6000)
    let restarted = false
    try {
      if (typeof location !== 'undefined' && location.hostname !== '127.0.0.1') {
        throw new ApiError('Откройте интерфейс на 127.0.0.1.')
      }
      const paths = ['checks', 'health', 'incidents', `metrics?window=${period}`]
      for (let attempt = 0; ; attempt++) {
        // Even a partial response can identify a restart. Never retain data
        // from the previous process while reporting a new process's error.
        const replies = await Promise.allSettled(paths.map(path => get(path, signal)))
        if (pending !== request) return
        if (frame && replies.some(r => r.status === 'fulfilled' && r.value.run_id !== frame?.run_id)) {
          restarted = true
          frame = undefined
        }
        // Explicit cancellation already returned at the identity check above.
        if (signal.aborted) throw new DOMException('Monitoring timeout', 'TimeoutError')
        try {
          const next = combine(replies.map(r => {
            if (r.status === 'rejected') throw r.reason
            return r.value
          }), period)
          if (frame && next.snapshot_id < frame.snapshot_id) throw new Conflict()
          frame = next
          error = undefined
          publish({ frame, requested, loading: false, restarted })
          return
        } catch (e) {
          if (!(e instanceof Conflict) || attempt > 0) throw e
        }
      }
    } catch (e) {
      if (pending === request) {
        error = message(e)
        publish({ frame, requested, loading: false, restarted, error })
      }
    } finally {
      clearTimeout(deadline)
      if (pending === request) pending = undefined
    }
  }
  return { refresh, cancel }
}
