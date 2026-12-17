<script lang="ts">
  import { onMount } from 'svelte'
  import { ChartColumn, Download } from '@lucide/svelte'
  import { trials } from './api'
  import type { Strategy } from './monitoring/contract'
  import { choices, visibleRows, type Trials, type TrialAttempt } from './trials'

  let { run, left, right }: { run: string; left?: Strategy; right?: Strategy } = $props()
  let data = $state.raw<Trials>()
  let failed = $state(false)
  let onlySuccess = $state(false)
  const controller = new AbortController()
  async function load() {
    failed = false
    try {
      const report = await trials(run, controller.signal)
      if (!controller.signal.aborted) data = report
    } catch {
      if (!controller.signal.aborted) failed = true
    }
  }
  onMount(() => {
    void load()
    return () => controller.abort()
  })

  const pair = $derived(left ? right && right.sha256 !== left.sha256 ? [left, right] : [left] : [])
  const options = $derived(data ? choices(data, pair.map(c => c.sha256)) : [])
  // User choice lasts only for this pair; a different pair starts at the first shared key.
  let selected = $derived(options[0])
  const rows = $derived(selected ? visibleRows(selected, onlySuccess) : [])
  const sources = { client: 'Клиент', router: 'Роутер', wsl: 'WSL' }
  const exclusions = {
    unknown_revision: 'Нет копии с таким SHA-256', unconfirmed: 'Ревизия не подтверждена',
    wrong_path: 'Путь не соответствует источнику', control_failed: 'Контроль не прошёл',
    control_unknown: 'Результат контроля неизвестен', skipped: 'Попытка пропущена',
    protocol_mismatch: 'Другой протокол ответа',
  } satisfies Record<NonNullable<TrialAttempt['exclusion']>, string>
  const reasons = {
    ok: 'Критерий выполнен', timeout: 'Таймаут', reset: 'Сброс соединения', tls: 'Ошибка TLS',
    http_status: 'Статус HTTP не подошёл', invalid_body: 'Ошибка содержимого',
    interrupted: 'Прервано', not_started: 'Не запущено',
  }
  const number = new Intl.NumberFormat('ru-RU', { maximumFractionDigits: 1 })
  const utc = (ms: number) => new Date(ms).toLocaleString('ru-RU', { timeZone: 'UTC' })
  function download() {
    if (!selected || !data?.dataset || !rows.length) return
    const report = {
      dataset: data.dataset, ...selected.key, only_successful: onlySuccess,
      revisions: pair.map(c => ({ id: c.id, args_sha256: c.sha256 })), rows,
    }
    const blob = new Blob([JSON.stringify(report, null, 2)], { type: 'application/json' })
    const link = document.createElement('a')
    link.href = URL.createObjectURL(blob)
    link.download = 'bnc-trials-report.json'
    try { link.click() } finally { URL.revokeObjectURL(link.href) }
  }
</script>

<section class="card trials" aria-label="Испытания">
  <div class="panel-top">
    <h2><ChartColumn/>Испытания</h2>
    {#if data?.dataset}
      <span class="badge">{data.dataset === 'demo' ? 'Демонстрационные данные' : 'Импорт владельца · условия указаны вручную'}</span>
    {/if}
  </div>
  {#if failed}
    <p class="notice error" role="alert">Не удалось загрузить испытания. <button onclick={load}>Повторить</button></p>
  {:else if !data}
    <p>Загрузка испытаний…</p>
  {:else if data.invalid}
    <p class="notice" role="alert">Журнал отклонён целиком. Проверьте доступ к <code>local/strategies/trials.json</code>,
      формат v1, уникальность ID и пределы 512 КиБ и 1000 попыток. После исправления перезапустите контроллер.</p>
  {:else}
    {#if data.unmatched_attempts}
      <p class="notice">Нет копии с соответствующим SHA-256. Исключено попыток по всему журналу: {data.unmatched_attempts}.</p>
    {/if}
    {#if !selected}
      <p>Нет испытаний для выбранных копий. Поместите готовые результаты в
        <code>local/strategies/trials.json</code> и перезапустите контроллер.</p>
    {:else}
      {@const key = selected.key}
      {@const context = key.context}
      {#if left && right && left.sha256 === right.sha256}
        <p>У копий совпадает SHA-256. Показана одна статистика.</p>
      {/if}
      <label class="picker">Условия
        <select bind:value={selected}>
          {#each options as option, i}
            {@const k = option.key}
            <option value={option}>
              {i + 1}. {k.context.target} · {k.context.probe} · {k.context.protocol.toUpperCase()} ·
              {sources[k.series_source]} / {k.path.toUpperCase()} · {k.context.campaign}
              {option.sides.every(Boolean) && pair.length > 1 ? ' · обе версии' : ''}
            </option>
          {/each}
        </select>
      </label>
      <p>Цель: <strong>{context.target}</strong> · Проверка: {context.probe} · Протокол: {context.protocol.toUpperCase()}
        · {sources[key.series_source]} / {key.path.toUpperCase()} · Серия сравнения: {context.campaign}</p>
      <details>
        <summary>Окружение и зависимости</summary>
        <p>{key.engine} · {key.engine_version} · Окружение: {context.environment} · Контроль: {context.control_set}<br/>
          SHA-256 зависимостей: <code>{key.dependencies_sha256}</code></p>
      </details>
      <div class="sides">
        {#each pair as copy, i (copy.sha256)}
          {@const totals = selected.sides[i]?.totals}
          <div class="side">
            <strong>{copy.id}</strong> · <code title={copy.sha256}>{copy.sha256.slice(0, 12)}…</code>
            {#if totals}
              <div class="score">
                {#if totals.success_percent === null}Нет данных
                {:else}{totals.successes} из {totals.successes + totals.failures} · {number.format(totals.success_percent)} %{/if}
              </div>
              <p>Успехи из зачтённых · Отказы: {totals.failures} · Исключено {totals.excluded}</p>
              <dl>
                <div><dt>Всего попыток</dt><dd>{totals.total}</dd></div>
                <div><dt>Медиана до заголовков</dt>
                  <dd>{totals.median_headers_ms === null ? '—' : `${number.format(totals.median_headers_ms)} мс`}</dd></div>
                <div><dt>Последний успех · UTC</dt>
                  <dd>{totals.last_success_ms === null ? '—' : utc(totals.last_success_ms)}</dd></div>
              </dl>
            {:else}<p>Нет сопоставимых данных</p>{/if}
          </div>
        {/each}
      </div>
      <p>Медиана только по зачтённым успехам. Привязка ревизии заявлена источником.
        Отметки владельца и текущие проверки WSL в расчёт не входят.</p>
      <details class="journal">
        <summary>Журнал испытаний · {rows.length}</summary>
        <div class="panel-top">
          <label><input type="checkbox" bind:checked={onlySuccess}/>Только успешные</label>
          <button onclick={download} disabled={!rows.length}><Download size={16}/>Скачать JSON · {rows.length}</button>
        </div>
        {#if rows.length}
          <div class="table-wrap">
            <table aria-label="Журнал испытаний">
              <thead><tr><th>Время · UTC</th><th>Ревизия</th><th>Серия / попытка</th>
                <th>Запрос → ответ</th><th>До заголовков</th><th>Результат</th><th>Причина</th></tr></thead>
              <tbody>
                {#each rows as row (row.attempt_id)}
                  <tr>
                    <td>{utc(row.at_ms)}</td>
                    <td>{pair.find(c => c.sha256 === row.args_sha256)?.id}<br/><code>{row.args_sha256.slice(0, 12)}</code></td>
                    <td>{row.series_id} / {row.attempt_id}</td>
                    <td>{context.protocol.toUpperCase()} → {row.observed?.toUpperCase() ?? '—'}</td>
                    <td>{row.headers_ms === null ? '—' : `${row.headers_ms} мс`}</td>
                    <td>{row.exclusion ? 'Исключено' : row.result === 'pass' ? 'Успех' : 'Отказ'}</td>
                    <td>{row.exclusion ? exclusions[row.exclusion] : reasons[row.reason]}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {:else}<p>Нет записей для показа.</p>{/if}
      </details>
    {/if}
  {/if}
</section>

<style>
  .trials { margin: var(--gap) 0; overflow-wrap: anywhere }
  .panel-top, label { display: flex; flex-wrap: wrap; align-items: center; gap: 10px }
  .picker { margin-top: 20px; font-weight: 550 }
  select { position: static; opacity: 1; width: auto; max-width: 100%; padding: 9px;
    background: white; border: 1px solid #d5d9e7; border-radius: 8px }
  .sides { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 340px), 1fr)); gap: 14px; margin-top: 16px }
  .side { background: #f7f8fc; border-radius: 12px; padding: 18px }
  .side p { margin: 6px 0; font-size: 13px }
  .score { font-size: 24px; font-weight: 650; margin-top: 12px }
  dl > div { min-height: 0; padding: 9px 0; font-size: 13px; flex-wrap: wrap }
  summary, button { color: #5740ce; cursor: pointer; font-weight: 550 }
  .journal .panel-top { margin-top: 18px }
  input { accent-color: var(--accent) }
  button:disabled { cursor: default; opacity: .6 }
  th, td { font-size: 13px; white-space: normal; min-width: 105px; padding: 11px 12px 11px 0 }
  td:last-child { min-width: 160px }
  .trials > :last-child { margin-bottom: 0 }
</style>
