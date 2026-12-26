<script lang="ts">
  import { Clock3, Globe, History, RefreshCw, X } from '@lucide/svelte'
  import { onMount, tick, untrack } from 'svelte'
  import type { Journal, JournalEntry, PageAttempt, SiteFrame } from './monitoring/contract'
  import { siteHistory } from './api'
  import { headers, highlightStatus } from './internet'
  import { time } from './display'
  import Notes from './Notes.svelte'

  let { frame, error, loading, refresh, active, manualRead }: {
    frame: SiteFrame | { source: 'openwrt'; data: SiteFrame['data'] }; error: string; loading: boolean; refresh: () => void
    active: boolean; manualRead: number
  } = $props()
  const data = $derived(frame.data)
  const router = $derived(frame.source === 'openwrt')
  const polls = $derived(data.ui_polls_per_minute ?? 12)
  let selected = $state('')
  let journal = $state.raw<Journal>()
  let journalError = $state(false)
  let panel = $state<HTMLElement>()
  let lastManual = -1
  const site = $derived(data.sites.find(s => s.id === selected))
  const entries = $derived(journal?.sites.find(s => s.id === selected)?.entries ?? [])
  // A clock-only publication keeps this key stable. One request covers every site.
  const historyKey = $derived(active && site
    ? `${site.id}:${site.measurement?.cycle ?? site.measurement?.measured_at_ms ?? 0}:${manualRead}` : '')
  $effect(() => {
    if (!historyKey) return
    const manual = manualRead
    const cached = untrack(() => journal && !journalError && lastManual === manual
      && (entries[0]?.cycle ?? 0) >= (site?.measurement?.cycle ?? 0))
    if (cached) return
    const request = new AbortController()
    const current = untrack(() => frame)
    if (current.source !== 'internet') return
    siteHistory(current, request.signal).then(result => {
      if (request.signal.aborted) return
      journal = result
      lastManual = manual
      journalError = false
    }).catch(() => {
      if (!request.signal.aborted) journalError = true
    })
    return () => request.abort()
  })
  async function toggle(id: string) {
    selected = selected === id ? '' : id
    await tick()
    if (selected) panel?.scrollIntoView({ block: 'nearest' })
  }
  let now = $state(performance.now())
  let received = $state(performance.now())
  let lastSnapshot = 0
  // Keep the last reading ageing even if the API stops answering.
  $effect(() => {
    if (lastSnapshot !== data.snapshot_id) {
      lastSnapshot = data.snapshot_id
      received = performance.now()
    }
  })
  onMount(() => {
    const timer = setInterval(() => now = performance.now(), 1000)
    return () => clearInterval(timer)
  })
  const age = (at: number) => data.at_s - at + Math.max(0, Math.floor((now - received) / 1000))
  const duration = (v: number | null | undefined) => v == null ? '—' : `${v} мс`
  const versions = { h2: 'HTTP/2', h3: 'HTTP/3', 'http/1.1': 'HTTP/1.1', 'http/1.0': 'HTTP/1.0' }
  const dnsErrors = {
    dns_timeout: 'Таймаут DNS', dns_error: 'Ошибка DNS', no_ipv4: 'Нет ответа с IPv4',
    non_public: 'Нет публичного IPv4', resolver_unavailable: 'Нет getent, не удалось запустить /usr/bin/dig',
    getent_unavailable: 'Не удалось запустить /usr/bin/getent',
  }
  const errors = {
    socket_mark: 'Не удалось установить метку сокета',
    tcp_connect: 'Не удалось подключиться по TCP', tcp_timeout: 'Таймаут TCP',
    tls_timeout: 'Таймаут TLS', quic_timeout: 'Таймаут QUIC', headers_timeout: 'Таймаут заголовков',
    body_timeout: 'Таймаут чтения тела', wrong_name: 'Имя сертификата не совпадает',
    untrusted: 'Сертификат не доверен', expired: 'Сертификат просрочен',
    alpn: 'Протокол не согласован', tls_handshake: 'Ошибка согласования TLS',
    quic_handshake: 'Ошибка согласования QUIC/TLS', udp: 'Не удалось открыть UDP',
    http: 'Ошибка протокола HTTP', headers: 'Не получены заголовки',
    version: 'Неожиданная версия HTTP', body: 'Ошибка чтения тела',
  } satisfies Record<NonNullable<PageAttempt['error']>, string>
  const reasons = {
    dns: 'Ошибка DNS, обе проверки пропущены', not_openwrt: 'Требуется OpenWrt',
    policy_missing: 'Нет отдельных правил OUTPUT для проб',
    policy_conflict: 'Правила OUTPUT неполны или изменены',
    policy_unreadable: 'Не удалось проверить iptables-legacy',
    no_listener: 'Слушатель очереди 200 не подтверждён',
  }
  const evidence = {
    counter_grew: 'Счётчик правила вырос', no_delta: 'Нет прироста счётчика, путь не подтверждён',
    window_lost: 'Условия изменились, путь не подтверждён',
  }
  function status(code: number) {
    if (code >= 300 && code < 400) return `${code} · Перенаправление`
    if (code === 403) return '403 · Доступ запрещён'
    if (code === 429) return '429 · Лимит запросов'
    return String(code)
  }
</script>

{#if !router}
<div class="title-row">
  <h1>Интернет с этого компьютера</h1>
  <div class="timestamp"><Clock3 size={15}/>{data.running && polls ? 'Идёт проверка' : 'Замеры каждые ' + data.interval_s + ' с'}</div>
  <button class="refresh" onclick={refresh} aria-busy={loading} title="Перечитать снимок без запуска проверок">
    <RefreshCw size={16} class={loading ? 'spin' : ''}/>Обновить
  </button>
</div>
{/if}
{#if error}<p class="notice error" role="alert">{error} Показан последний снимок.</p>{/if}

<section class="card">
  <div class="panel-top">
    <h2><Globe/>{router ? 'Сайты с Brume' : 'HTTPS-страницы'}</h2>
    <span class="timestamp">{router ? 'OUTPUT' : 'Linux / WSL'} · IPv4 · цикл №{data.cycle}</span>
  </div>
  {#if router}
    <p>Замеры каждые {data.interval_s} с · {polls ? `опрос API ${polls} раз/мин` : 'обновление вручную'}.
      Начало ответа страницы не подтверждает воспроизведение видео или работу клиента через FORWARD.</p>
  {/if}
  {#if router && data.compare_output}
    <p class="hint">Обычная проба и проба с меткой используют один IPv4. Счётчик относится к правилу OUTPUT.
      Применение конкретной стратегии не подтверждено.</p>
    {#each data.sites as site (site.id)}
      {@const m = site.measurement}
      {@const stale = !!error || (!!m && age(m.finished_at_s) >= 2 * data.interval_s)}
      <section class="paired">
        <div class="pairtitle"><strong>{site.label}</strong> {site.host}
          {#if stale}<span class="badge negative">Устарело</span>{/if}
        </div>
        {#if m}
          <small>Цикл №{m.cycle} · {time(m.measured_at_ms)} · {age(m.finished_at_s)} с назад · DNS
            {m.dns_error ? dnsErrors[m.dns_error] : m.address} · {duration(m.dns_ms)}</small>
          {#if m.engine?.state === 'skipped'}<p>Проба с меткой пропущена. {reasons[m.engine.reason]}.</p>{/if}
          {#each ['tcp', 'h3'] as protocol}
            {@const tcp = protocol === 'tcp'}
            {@const engine = m.engine?.state === 'measured' ? m.engine : null}
            {@const proof = engine && (tcp ? engine.tcp_evidence : engine.h3_evidence)}
            <div class="paths">
              <strong>{tcp ? 'HTTPS · TCP' : 'HTTP/3 · UDP'}</strong>
              <div><small>Direct · обычный OUTPUT</small>
                {@render reading(tcp ? m.tcp : m.h3, stale)}
              </div>
              <div><small>С меткой · цель NFQUEUE 200</small>
                {#if engine && proof}
                  {@render reading(tcp ? engine.tcp : engine.h3, stale || proof !== 'counter_grew')}
                  <small>{(tcp ? engine.tcp : engine.h3).error === 'socket_mark' ? 'Запрос не отправлен' : evidence[proof]}</small>
                {:else}—{/if}
              </div>
            </div>
          {/each}
        {:else}<p>Ожидание замера…</p>{/if}
        <Notes id={site.id} host={site.host}/>
      </section>
    {/each}
  {:else}
  <div class="table-wrap">
    <table aria-label={router ? 'Сайты с Brume' : 'Интернет с этого компьютера'}>
      <thead>
        <tr><th>Сайт и время замера</th><th>DNS</th><th>Попытка</th><th>Версия ответа</th>
          <th>HTTP-статус</th><th>Результат GET</th><th>До заголовков</th><th>Время попытки</th></tr>
      </thead>
      {#each data.sites as site (site.id)}
        {@const m = site.measurement}
        {@const stale = !!m && age(m.finished_at_s) >= 2 * data.interval_s}
        <tbody>
          {#each ['tcp', 'h3'] as transport}
            {@const tcp = transport === 'tcp'}
            {@const a = tcp ? m?.tcp : m?.h3}
            <tr>
              {#if tcp}
                <th scope="rowgroup" rowspan="2">
                  <strong>{site.label}</strong><small>{site.host}</small>
                  {#if m}
                    <small title={new Date(m.measured_at_ms).toLocaleString('ru-RU')}>
                      {time(m.measured_at_ms)} · {age(m.finished_at_s)} с назад
                    </small>
                    {#if stale || error}<span class="badge negative">Устарело</span>{/if}
                  {:else}<small>Ожидание замера</small>{/if}
                  {#if !router}<button class="history" aria-expanded={site.id === selected}
                    aria-label={`История: ${site.label}`} onclick={() => toggle(site.id)}>
                    <History size={14}/>История
                  </button>{/if}
                </th>
                <td rowspan="2">
                  {#if m}
                    {#if m.dns_error}<span class="failure">{dnsErrors[m.dns_error]}</span>
                    {:else}<strong>{m.address}</strong>{/if}
                    <small>{duration(m.dns_ms)}</small>
                  {:else}—{/if}
                </td>
              {/if}
              <td>
                {#if a}
                  <details>
                    <summary>{tcp ? 'HTTPS · TCP' : 'HTTP/3 · UDP'}</summary>
                    <small>Запрос: {tcp ? 'h2, http/1.1' : 'h3'}</small>
                    <small>ALPN: {a.alpn ?? '—'}</small>
                    {#if tcp}
                      <small>TCP: {duration(a.tcp_ms)}</small>
                      <small>TLS: {duration(a.tls_ms)}</small>
                    {:else}
                      <small>QUIC с TLS: {duration(a.quic_ms)}</small>
                    {/if}
                    <small>Префикс: {a.prefix_bytes === null ? '—' : `${a.prefix_bytes} Б`}</small>
                  </details>
                {:else}{tcp ? 'HTTPS · TCP' : 'HTTP/3 · UDP'}{/if}
              </td>
              <td>{a?.version ? versions[a.version] : '—'}</td>
              <td>{#if a?.status}
                <span class="badge" class:positive={highlightStatus(a, stale || !!error)}>
                  {status(a.status)}
                </span>
              {:else}—{/if}</td>
              <td class:failure={!!a?.error}>
                {a ? a.error ? errors[a.error] : 'Ответ получен' : m ? 'Пропущено' : '—'}
              </td>
              <td>{duration(a?.headers_ms)}</td>
              <td>{duration(a?.total_ms)}</td>
            </tr>
          {/each}
          {#if router}
            <tr><td colspan="8" class="notes"><Notes id={site.id} host={site.host}/></td></tr>
          {/if}
        </tbody>
      {/each}
    </table>
  </div>
  {/if}
  <p class="hint">Все попытки одного замера используют один IPv4. Нажмите на результат или транспорт, чтобы увидеть этапы соединения.
    Время попытки указано без DNS. Чтение завершается на первом блоке тела, в префиксе учитывается
    до 4096 Б. Размеры блоков могут различаться. Для сравнения задержек смотрите «До заголовков».
    Прочерк означает отсутствие данных.</p>
</section>
{#if site}
  <section class="card journal" bind:this={panel}>
    <div class="panel-top">
      <h2><History/>История · {site.label}</h2>
      <button onclick={() => selected = ''} aria-label="Закрыть историю"><X size={18}/></button>
    </div>
    <p>{site.host} · WSL · Связь с профилем не установлена. Последние 30 замеров в памяти до перезапуска.</p>
    {#if journalError}
      <p class="notice error" role="alert">Не удалось обновить историю. {journal ? 'Показаны прежние данные.' : ''} Нажмите «Обновить».</p>
    {/if}
    {#if journal}
      <p><strong>Получены заголовки</strong> · TCP: {headers(entries, 'tcp')} · H3: {headers(entries, 'h3')}
        <small>Финальные ответы из начатых попыток, включая HTTP 403, 429 и ошибки чтения тела.</small>
      </p>
      {#if entries.length}
        <div class="table-wrap">
          <table aria-label={`История: ${site.label}`}>
            <thead><tr><th>Цикл</th><th>Завершение</th><th>DNS</th>
              <th>TCP · до заголовков</th><th>H3 · до заголовков</th></tr></thead>
            <tbody>
              {#each entries as e (`${site.id}:${e.cycle}`)}
                <tr>
                  <td>№{e.cycle}</td><td>{new Date(e.measured_at_ms).toLocaleString('ru-RU')}</td>
                  <td class:failure={!!e.dns_error}>{e.dns_error ? dnsErrors[e.dns_error] : 'IPv4'} · {duration(e.dns_ms)}</td>
                  <td>{@render brief(e.tcp)}</td><td>{@render brief(e.h3)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {:else}<p>Ожидание первого замера.</p>{/if}
    {:else if !journalError}<p>Загрузка истории…</p>{/if}
  </section>
{/if}

{#snippet reading(a: PageAttempt | null, muted: boolean)}
  {#if a}
    <details>
      <summary>
        {#if a.status}<span class="badge" class:positive={highlightStatus(a, muted)}>{status(a.status)}</span>{/if}
        {#if a.error}<span class="failure">{errors[a.error]}</span>{/if}
        {a.version ? versions[a.version] : ''} · {duration(a.total_ms)}
      </summary>
      <small>ALPN {a.alpn ?? '—'} · До заголовков {duration(a.headers_ms)}</small>
      <small>{a.requested === 'h3' ? 'QUIC ' + duration(a.quic_ms) : 'TCP ' + duration(a.tcp_ms) + ' · TLS ' + duration(a.tls_ms)}
        · Префикс {a.prefix_bytes == null ? '—' : a.prefix_bytes + ' Б'}</small>
    </details>
  {:else}—{/if}
{/snippet}

{#snippet brief(a: JournalEntry['tcp'])}
  {#if a}
    {#if a.status}
      <strong>{a.version ? versions[a.version] : 'HTTP'} · {status(a.status)}</strong> · {duration(a.headers_ms)}
    {/if}
    {#if a.error}<small class="failure">{errors[a.error]}</small>{/if}
  {:else}Пропущено{/if}
{/snippet}
{#if !router}
<p>Проверяется только ответ страницы. Он не подтверждает воспроизведение видео YouTube или работу
  голосовых каналов Discord. Таймаут HTTP/3 сам по себе не объясняет причину задержки.</p>
<footer><span>Только чтение · снимок №{data.snapshot_id}</span><span>{polls ? `Опрос API · ${polls} раз/мин` : 'Обновление вручную'}</span></footer>
{/if}

<style>
  .paired { padding: 18px 0; border-top: 1px solid var(--line); overflow-wrap: anywhere }
  .pairtitle { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; color: var(--muted) }
  .paired strong { color: #202d46 }
  .paths { display: grid; grid-template-columns: 19% 1fr 1fr; gap: 12px; margin: 16px 0; font-size: 14px }
  .paths small { margin: 0 0 5px }
  .paths .badge { display: inline-flex; margin-right: 4px }
  .paths summary { line-height: 1.8 }
  @media (max-width: 650px) { .paths { grid-template-columns: 1fr } }
  table { font-size: 13px; font-variant-numeric: tabular-nums }
  td, th { padding: 14px 12px 14px 0 }
  td.notes { white-space: normal; padding-top: 6px }
  th[scope], td[rowspan], td.failure { white-space: normal; min-width: 115px; overflow-wrap: anywhere }
  th[scope] { min-width: 156px }
  th[scope] strong { font-size: 15px }
  td strong { color: #333a51 }
  small { display: block; color: var(--muted); font-size: 12px; font-weight: 450; margin-top: 5px }
  summary { color: #5740ce; cursor: pointer; font-weight: 550 }
  .failure { color: #a23a36 }
  .badge { width: fit-content }
  .history { color: #5740ce; margin-top: 9px; gap: 5px }
  .journal { margin-top: var(--gap); overflow-wrap: anywhere }
  .journal td { white-space: normal; min-width: 105px }
  .hint { margin-bottom: 0; border-top: 0 }
  @media (max-width: 700px) {
    h1 { font-size: 21px }
    .panel-top { flex-wrap: wrap }
  }
</style>
