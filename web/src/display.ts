import type { Observation, EngineState, QueueState } from './api'

export const engineLabel: Record<EngineState, string> = {
  running: 'Запущен', stopped: 'Остановлен', multiple: 'Несколько процессов', unknown: 'Неизвестно',
}
export const queueLabel: Record<QueueState, string> = {
  present: 'Правила найдены', absent: 'Правил нет', unknown: 'Неизвестно',
}

export function value<T>(reading: Observation<T>): T | undefined {
  return reading.state === 'known' ? reading.value : undefined
}

export function display<T>(reading: Observation<T>, format: (v: T) => string = String) {
  if (reading.state === 'known') return format(reading.value)
  return {
    missing: 'Нет команды',
    malformed: 'Ошибка разбора',
    unsupported: 'Не поддерживается',
    unmeasured: 'Неизвестно',
  }[reading.reason]
}

export function uptime(seconds: number) {
  const mins = Math.floor(seconds / 60)
  const hours = Math.floor(mins / 60)
  return `${Math.floor(hours / 24)} д ${hours % 24} ч ${mins % 60} мин`
}

export function time(ms: number) {
  return new Date(ms).toLocaleTimeString('ru-RU')
}

export function count(n: number) {
  return n.toLocaleString('ru-RU')
}
