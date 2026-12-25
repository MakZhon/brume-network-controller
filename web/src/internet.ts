import type { Group, JournalEntry, PageAttempt, Strategy } from './monitoring/contract.ts'

export function headers(entries: JournalEntry[], transport: 'tcp' | 'h3') {
  let started = 0, received = 0
  for (const e of entries) {
    const attempt = e[transport]
    if (!attempt) continue
    started++
    if (attempt.status !== null && attempt.status >= 200) received++
  }
  return started ? `${received} из ${started}` : 'Нет данных'
}

export function filters(group: Group) {
  return group.filters.map(f => `${f.protocol} · ${f.port ?? 'порт не распознан'}`).join(', ') || 'Не распознаны'
}
export const hostlist = (g: Group) => g.hostlist ? 'Есть ссылка' : 'Не обнаружена'

type Difference = { field: string; before: string; after: string }
export function compare(left: Strategy, right: Strategy) {
  const fields: Difference[] = [], labels: Difference[] = []
  function diff(list: Difference[], field: string, a?: string | null, b?: string | null) {
    if ((a ?? null) !== (b ?? null)) list.push({ field, before: a ?? '—', after: b ?? '—' })
  }
  diff(labels, 'Версия движка', left.labels.engine_version, right.labels.engine_version)
  diff(labels, 'Работала по отметке владельца', left.labels.worked_on, right.labels.worked_on)
  const available = left.parse !== 'unavailable' && right.parse !== 'unavailable'
  for (let i = 0; i < Math.max(left.groups.length, right.groups.length); i++) {
    const a = left.groups[i], b = right.groups[i], name = `Группа ${i + 1}`
    if (available) {
      if (!a || !b) {
        const describe = (g: Group) => `${filters(g)} · hostlist: ${hostlist(g)}`
        diff(fields, `${name} · ${a ? 'исчезла' : 'добавлена'}`, a && describe(a), b && describe(b))
      } else {
        diff(fields, `${name} · фильтры`, filters(a), filters(b))
        diff(fields, `${name} · hostlist`, hostlist(a), hostlist(b))
      }
    }
    const x = left.labels.groups[i + 1], y = right.labels.groups[i + 1]
    diff(labels, `${name} · сервис`, x?.service, y?.service)
    diff(labels, `${name} · назначение`, x?.purpose, y?.purpose)
  }
  return { fields, labels, available }
}

// Use the collector's clock for age at receipt and a browser-local delta afterwards.
export function deviceFreshness(at: number, measured: number | null, elapsedMs: number, unavailable: boolean) {
  const age = at - (measured ?? at) + Math.max(0, Math.floor(elapsedMs / 1000))
  return { age, stale: measured === null || unavailable || age >= 15 }
}

export function highlightStatus(attempt: Pick<PageAttempt, 'status' | 'error'>, stale: boolean) {
  return !stale && attempt.error === null && attempt.status !== null
    && attempt.status >= 200 && attempt.status < 300
}
