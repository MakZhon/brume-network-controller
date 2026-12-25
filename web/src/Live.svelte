<script lang="ts">
  import { Clock3, Download, History, Network, RefreshCw, Server, Waypoints, Box } from '@lucide/svelte'
  import type { LiveFrame } from './monitoring/contract'
  import { count, engineLabel, queueLabel, time, uptime } from './display'
  import { deviceFreshness, filters, hostlist } from './internet'
  import RouterSites from './RouterSites.svelte'
  let sites = $state<RouterSites>()

  let { frame, tab, error, loading, refresh }: {
    frame: LiveFrame; tab: number; error: string; loading: boolean; refresh: () => void
  } = $props()
  const lab = $derived(frame.source === 'lab')
  const live = $derived(frame.data.live)
  const device = $derived(live.device)
  // An unchanged publication must keep ageing if the tunnel or collector stops.
  const publication = $derived(JSON.stringify([frame.run_id, frame.snapshot_id]))
  let elapsedMs = $state(0)
  $effect(() => {
    if (!publication) return
    const received = performance.now()
    elapsedMs = 0
    const timer = setInterval(() => elapsedMs = performance.now() - received, 1000)
    return () => clearInterval(timer)
  })
  const freshness = $derived(deviceFreshness(frame.at_s, live.device_at_s, elapsedMs, !!error))
  const file = $derived(live.transfer)
  const disabled = $derived(!lab && live.network_error === 'not_configured')
  const stream = $derived(frame.data.health.streams[0])
  const history = $derived(frame.data.incidents)
  const labels: Record<string, string> = {
    healthy: 'Исправно', suspect: 'Подозрение на сбой', unknown: 'Нет оценки',
    network_outage: 'Контроли недоступны', degraded: 'Сбой', stale: 'Данные устарели',
    unsupported: 'Не поддерживается',
  }
  const errors = {
    not_configured: 'Измерения доступности не настроены. Профиль BNC_PROFILE не задан.',
    profile_unavailable: 'Файл профиля недоступен.', invalid_profile: 'Проверьте профиль и все три цели.',
    invalid_target: 'Некорректный адрес или имя TLS.', invalid_ca: 'Нет допустимого доверенного корня TLS.',
    unsupported_tls: 'TLS недоступен.', unsupported_h3: 'HTTP/3 недоступен.', udp_unavailable: 'Не удалось открыть UDP.',
    interrupted: 'Измерение прервано.', watchdog: 'Истёк срок цикла.', probe_error: 'Измерение недоступно.',
  }
  const reasons: Record<string, string> = {
    missing: 'Нет источника', malformed: 'Ошибка разбора', unsupported: 'Не поддерживается',
    unmeasured: 'Нет замера', limit: 'Превышен лимит', denied: 'Нет доступа или ошибка команды',
  }
  type Reading<T> = { state: 'known'; value: T } | { state: 'unknown'; reason: string }
  function show<T>(r: Reading<T>, format: (v: T) => string = String) {
    return r.state === 'known' ? format(r.value) : reasons[r.reason]
  }
  function name(key: string) {
    return key === 'network' ? (lab ? 'Локальные контроли' : 'Контроли HTTPS')
      : key === 'file_h3' ? 'HTTP/3' : 'HTTP/2'
  }
  function detail(value: string | null) {
    if (value === null) return 'Не запускался'
    if (value === 'OK') return 'Получен ответ'
    if (value === 'FirstResponse') return 'Таймаут заголовков'
    if (value === 'Deadline') return 'Истёк срок попытки'
    if (value === 'Idle') return 'Простой передачи'
    if (value === 'ConnectTimeout') return 'Таймаут подключения'
    if (value === 'NoCommonAlpn' || value === 'MissingAlpn') return 'Протокол не согласован (ALPN)'
    if (value === 'WrongName') return 'Имя в сертификате не совпадает'
    if (value === 'Expired') return 'Срок сертификата истёк'
    if (value === 'UntrustedCa') return 'Нет доверия к сертификату'
    if (value === 'Handshake') return 'Ошибка согласования TLS'
    return value
  }
</script>

<div class="title-row">
  <h1>{['Обзор', 'Доступность', 'Система', 'История инцидентов'][tab]}</h1>
  <div class="timestamp"><Clock3 size={15}/>Снимок в {time(live.timestamp)}</div>
  <button class="refresh" onclick={() => { refresh(); void sites?.refresh() }} aria-busy={loading}>
    <RefreshCw size={16} class={loading ? 'spin' : ''}/>Обновить
  </button>
</div>
{#if error}<p class="notice error" role="alert">{error} Последний снимок может быть устаревшим.</p>{/if}
{#if !lab && (tab === 0 || tab === 2)}{@render equipment()}{/if}
{#if !lab && (tab === 0 || tab === 1)}
  {#key frame.run_id}
    <RouterSites run={frame.run_id} linux={device?.source === 'linux'} bind:this={sites}/>
  {/key}
{/if}
{#if disabled && (tab === 0 || tab === 1)}
  <details class="card">
    <summary>Тестовый файл · BNC_PROFILE не задан</summary>
    <p>Контрольная передача отключена. Проверки страниц настраиваются отдельно.</p>
  </details>
{:else if tab === 0 || tab === 1}
  <div class="details">
    <section class="card platform" aria-live="polite">
      <div class="panel-top">
        <h2><Download/>Тестовый файл</h2>
        <span class="badge">{lab ? 'Loopback' : 'OUTPUT'} · IPv4</span>
      </div>
      {#if live.network_error}
        <p>{errors[live.network_error]}</p>
      {:else if file}
        {#if stream.freshness === 'stale'}<strong>Последний результат устарел</strong>{/if}
        <div class="model">
          {#if file.result === 'received'}
            Файл получен по {file.protocol === 'http2' ? 'HTTP/2' : 'HTTP/3'} · {file.bytes} байта
          {:else}
            {{ failed: 'Файл не получен', unknown: 'Недостаточно данных', budget_expired: 'Исчерпан бюджет загрузки' }[file.result]}
          {/if}
        </div>
        <div class="board">Цикл №{stream.last?.seq} · Попыток: {file.attempts} · {file.elapsed_ms} мс
          {#if stream.last} · {frame.at_s - stream.last.received_at} с назад{/if}
        </div>
      {:else}
        <p>Ожидание первого измерения…</p>
      {/if}
      <p class="hint">{lab
        ? 'Локальный стенд · каждые 4 с. Сервер временно задерживает ответ HTTP/3. После трёх отказов открывается инцидент, после трёх успехов HTTP/3 он закрывается.'
        : 'Проверка с устройства по профилю владельца. Результат не характеризует трафик клиентов через FORWARD.'}</p>
    </section>
    <section class="card network">
      <h2><Network/>Состояние проверок</h2>
      <div class="table-wrap">
        <table>
          <thead><tr><th>Проверка</th><th>Последняя попытка</th><th>Оценка Monitor</th><th>Инцидент</th></tr></thead>
          <tbody>
            {#each ['file_h3', 'file_h2', 'network'] as key}
              {@const row = stream.series[key]}
              <tr>
                <td><strong>{name(key)}</strong></td>
                <td>{!file ? '—' : key === 'network' ? file.controls.map(detail).join(' / ') : detail(key === 'file_h3' ? file.h3 : file.h2)}</td>
                <td><span class="badge" class:positive={row.status === 'healthy'} class:negative={!!row.active}>{labels[row.status]}</span></td>
                <td>{#if row.active}Открыт с цикла №{row.active.opened_seq} · успехов {row.recovery_streak}/3{:else}—{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </section>
  </div>
{/if}
{#if tab !== 2 && (!disabled || tab === 3)}
  <section class="card history">
    <h2><History/>Инциденты · последние события</h2>
    {#each history.active as event}
      <p><strong>{name(event.id.series)}</strong> · открыт в цикле №{event.seq} (+{event.at_s} с)</p>
    {/each}
    {#each history.completed as item}
      <p><strong>{name(item.opened.id.series)}</strong> · открыт в цикле №{item.opened.seq} ·
        восстановление в цикле №{item.closed.seq} · длился {item.closed.at_s - item.opened.at_s} с</p>
    {/each}
    {#if !history.active.length && !history.completed.length}<p>Событий пока нет.</p>{/if}
  </section>
{/if}
{#if lab && (tab === 0 || tab === 2)}{@render equipment()}{/if}
{#snippet equipment()}
  {#if device && live.device_at_s !== null}
    <div class="details">
      <section class="card panel">
        <div class="panel-top">
          <h2><Server/>{device.source === 'linux' ? 'Локальная система Linux' : 'Устройство OpenWrt'}</h2>
          <span class="badge" class:negative={freshness.stale}>
            {freshness.stale ? 'Устарело · ' : ''}{freshness.age} с назад
          </span>
        </div>
        <dl>
          <div><dt>ОС</dt><dd>{show(device.os)}</dd></div>
          <div><dt>Модель</dt><dd>{show(device.model)}</dd></div>
          <div><dt>Аптайм</dt><dd>{show(device.system.uptime_seconds, uptime)}</dd></div>
          <div><dt>Процессор</dt><dd>{show(device.system.cpu_percent, n => `${n}%`)}</dd></div>
          <div><dt>Память</dt><dd>{show(device.system.memory, m => `${Math.round(m.used_kib / 1024)} из ${Math.round(m.total_kib / 1024)} МиБ`)}</dd></div>
        </dl>
      </section>
      <section class="card panel">
        <h2><Network/>Интерфейсы устройства</h2>
        <dl>
          <div><dt>Интерфейсы</dt><dd>{show(device.interfaces, v => v.join(', '))}</dd></div>
          <div><dt>Маршрут по умолчанию · IPv4</dt><dd>{show(device.default_route)}</dd></div>
        </dl>
        {#if lab}<p class="hint">Источник: локальный Linux. Файл передаётся только через 127.0.0.1. Данные Brume не запрашиваются.</p>{/if}
      </section>
      {#if !lab}
        <section class="card panel">
          <div class="panel-top"><h2><Box/>nfqws2</h2><span class="badge" class:positive={!freshness.stale && device.engine.state === 'running'}>{freshness.stale ? 'Последний снимок · ' : ''}{engineLabel[device.engine.state]}</span></div>
          <dl>
            <div><dt>Управление</dt><dd>Внешний владелец</dd></div>
            <div><dt>Процессы</dt><dd>{show(device.engine.processes, ps => ps.map(p => `PID ${p.pid}`).join(', ') || 'Нет процессов')}</dd></div>
            <div><dt>Ссылка в аргументах</dt><dd>{show(device.args, yes => yes ? '/opt/zapret2/youtube-working.args' : 'Не найдена')}</dd></div>
            {#if device.disk?.state === 'known'}
              <div><dt>Файл на диске</dt><dd>{device.disk.value.partial ? 'Частичный разбор' : 'Группы распознаны'}</dd></div>
              {#each device.disk.value.groups as group}
                <div><dt>№{group.number} · {filters(group)}</dt><dd>Список доменов: {hostlist(group)}</dd></div>
              {/each}
            {:else}
              <div><dt>На диске</dt><dd>{show(device.profiles, ps => ps.map((p, i) => `№${i+1}: ${p.join(', ') || 'протокол неизвестен'}`).join(' · '))}</dd></div>
            {/if}
          </dl>
          <p class="hint">Содержимое файла на диске не подтверждает, что процесс загрузил эту версию.</p>
        </section>
        <section class="card panel">
          <div class="panel-top"><h2><Waypoints/>NFQUEUE 200</h2><span class="badge">{freshness.stale ? 'Последний снимок · ' : ''}{queueLabel[device.firewall.state]}</span></div>
          <dl>
            <div><dt>Backend</dt><dd>{show(device.firewall.backend)}</dd></div>
            <div><dt>Слушатель очереди</dt><dd>{show(device.listener, yes => yes ? 'Подтверждён' : 'Не обнаружен')}</dd></div>
            <div><dt>mangle / FORWARD</dt><dd>{show(device.firewall.rules, rules => rules.map(r => `${r.protocol.toUpperCase()}: ${count(r.packets)} пак. / ${count(r.bytes)} Б`).join(' · ') || 'Правил нет')}</dd></div>
          </dl>
          <p class="hint">Связь слушателя с конкретным процессом не установлена. Абсолютные счётчики правил не показывают выбранную стратегию и успех загрузки.</p>
        </section>
      {/if}
    </div>
  {:else}
    <p>Ожидание снимка устройства…</p>
  {/if}
{/snippet}
<footer><span>Только чтение · {lab ? 'Локальный стенд' : 'OpenWrt'} · снимок №{frame.snapshot_id}</span><span>Автообновление</span></footer>

<style>
  summary { cursor: pointer }
  .history { margin-block: var(--gap) }
  .history p:last-child { margin-bottom: 0 }
  .platform .hint { margin: 18px 0 0 }
  .platform .model { margin-top: 6px }
  .platform { grid-column: 1 / -1 }
  .platform .board { max-width: none }
  .panel { grid-column: auto }
  .network h2, .panel h2 { margin-bottom: 8px }
  p { color: var(--muted); line-height: 1.5 }
  dt { flex-shrink: 1 }
  @media (max-width: 700px) {
    .details { grid-template-columns: minmax(0, 1fr) }
    .panel, .platform { grid-column: 1 / -1 }
  }
</style>
