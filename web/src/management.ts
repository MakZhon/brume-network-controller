import type { Registry, Strategy } from './monitoring/contract.ts'

export type Revision = Pick<Strategy, 'id' | 'sha256'>
export type Preview = {
  plan: string | null; generation: number; from: Strategy; to: Strategy; window_ms: number
}
export type Operation = {
  id: string; generation: number; from: Revision; to: Revision; stage: 'prepared' | 'checking' | 'waiting'
}
export const outcomes = {
  confirmed: 'Оставлено по подтверждению',
  manual: 'Возвращено вручную',
  restart: 'База восстановлена при запуске',
  expired: 'Срок истёк · база восстановлена',
  not_ready: 'Смена отменена · помощник не готов',
  check_failed: 'База восстановлена · проверка не пройдена',
}
export type Report = {
  state: {
    generation: number; active: Revision; confirmed: Revision; previous: Revision | null
    pending: Operation | null
    history: { at_ms: number; operation: Operation; outcome: keyof typeof outcomes }[]
  }
  catalog: Registry; remaining_ms: number | null; window_ms: number
}

export class StandError extends Error {
  readonly status: number
  constructor(status: number, message='Локальный запрос отклонён') {
    super(message)
    this.status = status
  }
}

type Action = 'preview' | 'apply' | 'confirm' | 'rollback' | 'draft'
export async function management(token: string, action?: Action, body?: object) {
  if (location.hostname !== '127.0.0.1' || !/^[a-f0-9]{64}$/.test(token)) throw new StandError(401)
  const response = await fetch(`/api/v1/management/${action ?? 'state'}`, {
    method: action ? 'POST' : 'GET',
    body: action ? JSON.stringify(body) : undefined,
    headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
    mode: 'same-origin', redirect: 'error', cache: 'no-store', credentials: 'omit',
    signal: AbortSignal.timeout(6500),
  })
  if (action==='draft' && response.status===422) throw new StandError(422,(await response.json()).error)
  if (!response.ok) throw new StandError(response.status)
  return response.json()
}
