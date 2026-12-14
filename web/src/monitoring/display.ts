import { RECOVERY_PASSES, type Check, type Counts, type Frame, type Key, type Row, type Sample, type Stream } from './contract.ts'

const lookup = (labels: Record<string, string>, name: string) =>
  Object.hasOwn(labels, name) ? labels[name] : name.replaceAll('_', ' ')
export const service = (id: string) => lookup({ youtube: 'YouTube', discord: 'Discord' }, id)
export const device = (k: Key) =>
  `${lookup({ client_a: 'Клиент A', client_b: 'Клиент B', router_a: 'Brume' }, k.probe_id)} · IP${k.family}`
export const protocol = (p?: string) => p
  ? lookup({ tcp: 'TCP', http2: 'HTTP/2', http3: 'HTTP/3', websocket: 'WebSocket' }, p) : 'Нет данных'
export const capability = (c: Check) => lookup({
  network: 'Интернет', web: 'Страница', api: 'API', video: 'Видео',
  voice_media: 'Голос', voice_signaling: 'Сигнализация', gateway: 'Шлюз',
}, c.capability)
export const method = (c: Check) => lookup({
  control_pair: 'Два контроля связи', http_request: 'Запрос HTTP', media_download: 'Загрузка видеофрагмента',
  websocket_exchange: 'Обмен через WebSocket', voice_session: 'Установка голосовой сессии',
  bidirectional_audio: 'Двусторонняя передача звука',
}, c.probe_kind)
export function title(c: Check, full = false) {
  return [full && c.service_id && service(c.service_id), capability(c),
    c.service_id && c.expected_protocol && protocol(c.expected_protocol)].filter(Boolean).join(' · ')
}
export const reason = (r: string) => lookup({
  stall: 'Передача остановилась', timeout: 'Время ожидания истекло', unspecified: 'Причина не указана',
  missing: 'Измерение пропущено', expired_media: 'Срок действия ссылки на медиа истёк',
  baseline_down: 'Оба контроля связи завершились сбоем', baseline_conflict: 'Результаты противоречат отказу сети',
  baseline_missing: 'Нет подтверждения связи по контролям', protocol_mismatch: 'Протокол не совпал с ожидаемым',
  unsupported_transport: 'Источник не поддерживает этот транспорт',
}, r)
export const outcomes = { pass: 'Успех', fail: 'Сбой', unknown: 'Нет оценки', unsupported: 'Нет поддержки' }
export const statuses = {
  healthy: 'В норме', degraded: 'Сбой', suspect: 'Подозрение', unknown: 'Нет данных',
  unsupported: 'Нет поддержки', stale: 'Устарело', network_outage: 'Нет связи',
}
export const freshness = { unknown: 'Нет замеров', fresh: 'Актуально', stale: 'Устарело' }
export function elapsed(s: number) {
  const pad = (n: number) => String(n).padStart(2, '0')
  return (s >= 3600 ? `${pad(Math.floor(s / 3600))}:` : '') + `${pad(Math.floor(s / 60) % 60)}:${pad(s % 60)}`
}
export const percent = (v: Counts | null) => v?.success_percent == null ? 'Нет оценки'
  : v.success_percent.toLocaleString('ru-RU', { maximumFractionDigits: 1 }) + '%'
export const totals = (v: Counts | null) => v
  ? `Успешно: ${v.pass} · Сбои: ${v.fail} · Без оценки: ${v.skipped}` : 'Нет замеров'
export const services = (frame: Frame) =>
  [...new Set([...frame.catalog.values()].flatMap(c => c.service_id === null ? [] : [c.service_id]))]
export const rowsFor = (frame: Frame, group: string) =>
  [...frame.catalog.values()].filter(c => c.service_id === null || c.service_id === group)
export function preferred(rows: Check[], stream: Stream) {
  return rows.find(c => stream.series[c.series].active)
    ?? rows.find(c => c.capability === 'voice_media' || (c.capability === 'video' && c.expected_protocol === 'http3'))
    ?? rows.find(c => c.service_id !== null) ?? rows[0]
}

// Use actual cycles, not at_s minus a nominal polling period. Samples outside
// the voting window are marked as historical, never reintroduced as votes.
export function columns(stream: Stream) {
  const cycles = new Map<number, Sample['stamp']>()
  for (const row of Object.values(stream.series)) {
    for (const { stamp } of row.window) cycles.set(stamp.seq, stamp)
    if (row.latest) cycles.set(row.latest.stamp.seq, row.latest.stamp)
  }
  const stamps = [...cycles.values()].sort((a, b) => a.seq - b.seq).slice(-5)
  return [...Array<null>(5 - stamps.length).fill(null), ...stamps]
}
export function points(stream: Stream, series: string) {
  const row = stream.series[series]
  const marks = new Map<number, { sample: Sample; context: string }>()
  for (const { opened, closed } of stream.incidents) {
    if (opened.id.revision !== stream.revision || opened.id.series !== series) continue
    for (const event of [opened, closed]) {
      if (!event) continue
      const context = `${event === opened ? 'Открытие' : 'Завершение'} в ${elapsed(event.at_s)}`
      for (const sample of event.evidence) marks.set(sample.stamp.seq, { sample, context })
    }
  }
  if (row.latest) marks.set(row.latest.stamp.seq, { sample: row.latest, context: 'Последний замер' })
  for (const sample of row.window) marks.set(sample.stamp.seq, { sample, context: '' })
  return marks
}

export function lastResult(row: Row) {
  if (!row.latest) return 'Измерений пока нет.'
  const { assessed, stamp } = row.latest
  const label = assessed.reason ? `${outcomes[assessed.outcome]}: ${reason(assessed.reason)}` : outcomes[assessed.outcome]
  const streak = row.active && row.status !== 'stale' ? ` Успехов подряд: ${row.recovery_streak} из ${RECOVERY_PASSES}.` : ''
  return `${elapsed(stamp.received_at)} · ${label}.${streak}`
}

export function summary(frame: Frame, stream: Stream, group: string) {
  const active = stream.incidents.filter(e => !e.closed)
  const count = `Открытых инцидентов: ${active.length}.`
  if (!stream.last) return ['unknown', 'Измерений пока нет', 'Для выбранного источника, пути и версии IP замеров нет.']
  if (stream.freshness === 'stale') return ['stale', 'Данные устарели', `Текущее состояние неизвестно. ${count}`]
  const all = [...frame.catalog.values()]
  const healthy = (id: string, check: string) => all.some(c => c.service_id === id && c.check_id === check
    && stream.series[c.series].status === 'healthy')
  const voice = all.find(c => c.service_id === 'discord' && c.check_id === 'voice_media')
  const restored = voice && healthy('discord', 'voice_media') && stream.incidents.some(e =>
    e.opened.id.series === voice.series && e.opened.id.revision === stream.revision && e.closed?.change.event === 'recovered')
  const first = active.find(e => frame.catalog.get(e.opened.id.series)?.service_id === group) ?? active[0]
  if (first) {
    const c = frame.catalog.get(first.opened.id.series)!
    const row = stream.series[c.series]
    const name = title(c, true)
    if (row.recovery_streak) return ['suspect', `Идёт восстановление · ${name}`,
      `Успешных проверок подряд: ${row.recovery_streak} из ${RECOVERY_PASSES}. ${count}`]
    if (row.status === 'network_outage') return ['degraded', 'Оба контроля связи недоступны', 'Результаты сервисов исключены из оценки.']
    if (row.status !== 'degraded') return ['unknown', `Инцидент открыт · ${name}`, lastResult(row)]
    if (c.service_id === 'youtube' && c.check_id === 'video_quic' && row.latest?.assessed.reason === 'stall') {
      const observed = 'service' in row.latest.raw && row.latest.raw.service?.observed_protocol === 'http3'
      const facts = [
        !observed && 'Ожидался HTTP/3. Фактический протокол не подтверждён.',
        healthy('youtube', 'web_tcp') && 'Страница открывается.',
        healthy('youtube', 'video_tcp') && 'Проверка видео по TCP успешна.',
        restored && 'Голос Discord восстановлен.',
      ].filter(Boolean)
      return ['degraded', observed ? 'Видео YouTube по HTTP/3 зависает' : 'Загрузка видео YouTube остановилась',
        facts.join(' ') || count]
    }
    if (c === voice && healthy('discord', 'voice_signaling')) {
      return ['degraded', 'Сбой голосовой связи Discord', 'Сигнализация работает, передача звука не проходит.']
    }
    return ['degraded', `Сбой проверки · ${name}`, count]
  }
  const suspect = all.find(c => stream.series[c.series].status === 'suspect')
  if (suspect) return ['suspect', 'Есть отдельные сбои', `${title(suspect, true)}. Открытых инцидентов нет.`]
  if (stream.incidents.some(e => e.closed?.change.event === 'superseded' && e.closed.change.detail.by === stream.revision)) {
    return ['info', 'Конфигурация изменилась', 'Смена ревизии завершила прошлый инцидент. Восстановление не подтверждено.']
  }
  return ['info', 'Открытых инцидентов нет', restored ? 'Голос Discord восстановлен.' : 'Статусы отдельных проверок показаны в матрице.']
}
