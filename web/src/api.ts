import { parseJournal, parseLive, parseRegistry, parseRouterSites, parseSites, type LiveFrame, type SiteFrame } from './monitoring/contract.ts'
import { parseTrials } from './trials.ts'

export type Observation<T> =
  | { state: 'known'; value: T }
  | { state: 'unknown'; reason: 'missing' | 'malformed' | 'unsupported' | 'unmeasured' }

export const scenarios = {
  running: 'Штатная работа',
  stopped: 'Процесс остановлен',
  multiple: 'Несколько процессов',
  no_queue: 'Нет правил очереди',
  missing_commands: 'Нет команд',
  malformed: 'Ошибка разбора',
  unsupported: 'Другой firewall',
}
export type Scenario = keyof typeof scenarios
export type EngineState = 'running' | 'stopped' | 'multiple' | 'unknown'
export type QueueState = 'present' | 'absent' | 'unknown'

interface Platform {
  model: string
  board: string
  uname: string
  firmware: string
  openwrt: string
  cpu: string
  cores: number
  lan: string
  wan: string
  flash_free_kib: number
  procd_capabilities: string[]
  boot_service: string
  firewall_script: string
  profile_sha256: string
  release_sha256: string
}

interface Engine {
  name: string
  state: EngineState
  processes: Observation<{ pid: number; argv: string[] }[]>
  version: Observation<string>
  lua_version: Observation<string>
  active_queue: Observation<number>
  last_exit: Observation<number>
}

export interface Snapshot {
  api_version: 'v1'
  source: 'mock'
  freshness: 'fixture'
  timestamp: number
  scenario: Scenario
  data: {
    system: {
      platform: Observation<Platform>
      memory: Observation<{ total_kib: number; used_kib: number }>
      cpu_percent: Observation<number>
      uptime_seconds: Observation<number>
    }
    engines: [Engine]
    firewall: {
      state: QueueState
      backend: Observation<string>
      queue: number
      rules: Observation<{ protocol: string; packets: number; bytes: number }[]>
    }
    playback: Observation<boolean>
    history: { timestamp: number; scenario: Scenario; engine: EngineState; firewall: QueueState }[]
  }
}

// Validate JSON before replacing the last renderable snapshot. A missing
// observation is a broken response, while an explicit "unknown" is valid.
type Check = (v: unknown) => boolean
function record(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
}
const fields = <T>(checks: Record<keyof T, Check>): Check => {
  const entries = Object.entries<Check>(checks)
  return v => record(v) && entries.every(([k, check]) => check(v[k]))
}
const oneOf = (...values: string[]): Check => v => typeof v === 'string' && values.includes(v)
const list = (check: Check): Check => v => Array.isArray(v) && v.every(check)
const text: Check = v => typeof v === 'string'
const natural = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0
const reason = oneOf('missing', 'malformed', 'unsupported', 'unmeasured')
const observation = (check: Check): Check => v => record(v) && (
  (v.state === 'unknown' && reason(v.reason)) || (v.state === 'known' && check(v.value))
)

const engineState = oneOf('running', 'stopped', 'multiple', 'unknown')
const queueState = oneOf('present', 'absent', 'unknown')
const platform = fields<Platform>({
  model: text, board: text, uname: text, firmware: text, openwrt: text, cpu: text,
  cores: natural, lan: text, wan: text, flash_free_kib: natural, procd_capabilities: list(text),
  boot_service: text, firewall_script: text, profile_sha256: text, release_sha256: text,
})
const engine = fields<Engine>({
  name: v => v === 'nfqws2',
  state: engineState,
  processes: observation(list(v => record(v) && natural(v.pid) && list(text)(v.argv))),
  version: observation(text), lua_version: observation(text),
  active_queue: observation(natural), last_exit: observation(Number.isSafeInteger),
})
type Data = Snapshot['data']
const validData = fields<Data>({
  system: fields<Data['system']>({
    platform: observation(platform),
    memory: observation(v => record(v) && natural(v.total_kib) && v.total_kib > 0
      && natural(v.used_kib) && v.used_kib <= v.total_kib),
    cpu_percent: observation(v => natural(v) && v <= 100),
    uptime_seconds: observation(natural),
  }),
  engines: v => Array.isArray(v) && v.length === 1 && engine(v[0]),
  firewall: fields<Data['firewall']>({
    state: queueState, backend: observation(text), queue: natural,
    rules: observation(list(v => record(v) && oneOf('tcp', 'udp')(v.protocol)
      && natural(v.packets) && natural(v.bytes))),
  }),
  playback: v => record(v) && v.state === 'unknown' && reason(v.reason),
  history: list(fields<Data['history'][number]>({
    timestamp: natural, scenario: oneOf(...Object.keys(scenarios)), engine: engineState, firewall: queueState,
  })),
})

async function request(path: string, signal?: AbortSignal) {
  if (typeof location !== 'undefined' && location.hostname !== '127.0.0.1') {
    throw new Error('Откройте интерфейс на 127.0.0.1')
  }
  if (signal?.aborted) throw new DOMException('Request cancelled', 'AbortError')
  const controller = new AbortController()
  const cancel = () => controller.abort()
  signal?.addEventListener('abort', cancel, { once: true })
  const timer = setTimeout(() => controller.abort(new DOMException('API timeout', 'TimeoutError')), 6000)
  try {
    const response = await fetch(path, {
      signal: controller.signal,
      cache: 'no-store',
      redirect: 'error',
    })
    if (!response.ok) throw new Error(`API: HTTP ${response.status}`)
    return await response.json()
  } finally {
    clearTimeout(timer)
    signal?.removeEventListener('abort', cancel)
  }
}
export async function strategies(run: string, signal: AbortSignal) {
  return parseRegistry(await request('/api/v1/strategies', signal), run)
}
export async function trials(run: string, signal: AbortSignal) {
  return parseTrials(await request('/api/v1/trials', signal), run)
}
export async function siteHistory(frame: SiteFrame, signal: AbortSignal) {
  return parseJournal(await request('/api/v1/site-history', signal), frame)
}
export async function routerSites(run: string, signal: AbortSignal) {
  return parseRouterSites(await request('/api/v1/sites', signal), run)
}

function mock(snapshot: Snapshot, scenario: Scenario): Snapshot {
  if (snapshot?.api_version !== 'v1' || snapshot.source !== 'mock'
    || snapshot.freshness !== 'fixture' || snapshot.scenario !== scenario
    || !natural(snapshot.timestamp) || !validData(snapshot.data)) {
    throw new Error('Ожидался mock-снимок API v1')
  }
  return snapshot
}

export async function loadStatus(scenario: Scenario): Promise<Snapshot> {
  return mock(await request(`/api/v1/status?scenario=${scenario}`), scenario)
}

export async function current(): Promise<LiveFrame | SiteFrame | Snapshot | { source: 'manage-local' }> {
  const data = await request('/api/v1/status')
  if (data?.source === 'manage-local' && data.api_version === 'v1') return { source: 'manage-local' }
  if (data?.source === 'internet') return parseSites(data)
  return data?.source === 'mock' ? mock(data, 'running') : parseLive(data)
}
