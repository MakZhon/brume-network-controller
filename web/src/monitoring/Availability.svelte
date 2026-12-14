<script lang="ts">
  import { onMount, tick } from 'svelte'
  import {
    Activity, ChevronDown, CircleAlert, Clock3, History, Layers, LoaderCircle,
    Monitor, RefreshCw, Router, TriangleAlert,
  } from '@lucide/svelte'
  import { reader, type View } from './client'
  import { incidentKey, streamKey, type Frame, type Incident, type Period } from './contract'
  import { device, elapsed, freshness, preferred, rowsFor, services, summary } from './display'
  import Matrix from './Matrix.svelte'
  import Detail from './Detail.svelte'
  import HistoryList from './HistoryList.svelte'
  import Devices from './Devices.svelte'
  import Modal from './Modal.svelte'
  import Graph from './Graph.svelte'
  import Evidence from './Evidence.svelte'
  import './monitoring.css'

  const tabs = [
    { name: 'Проверки', icon: Activity },
    { name: 'Устройства', icon: Monitor },
    { name: 'Инциденты', icon: History },
  ]
  let page = $state(0)
  let source = $state('')
  let group = $state('')
  let series = $state('')
  let modal = $state<'graph' | 'raw' | 'incident'>()
  let eventId = $state('')
  let notice = $state('')
  let view = $state.raw<View>({ loading: true, requested: '1h' })
  const progress = $derived(view.loading ? `Обновление · ${view.requested === '1h' ? '1 ч' : '24 ч'}…` : '')
  const frame = $derived(view.frame)
  const stream = $derived(frame?.streams.get(source))
  const check = $derived(frame?.catalog.get(series))
  const incident = $derived(stream?.incidents.find(e => incidentKey(e.opened.id) === eventId))
  let timer: ReturnType<typeof setTimeout>
  const client = reader(next => {
    if (next.restarted) {
      notice = 'Новый запуск API. Данные предыдущего запуска сброшены.'
      modal = undefined
      source = group = series = eventId = ''
    }
    if (next.frame && next.frame !== frame) reconcile(next.frame)
    if (!next.loading) timer = setTimeout(() => refresh(), 30000)
    view = next
  })

  function reconcile(next: Frame) {
    const groups = services(next)
    if (!next.streams.has(source)) {
      if (source) notice = 'Выбранного потока больше нет. Показан другой источник.'
      source = [...next.streams.keys()].sort()[0]
      modal = undefined
    }
    const current = next.streams.get(source)!
    if (!groups.includes(group)) group = groups.includes('youtube') ? 'youtube' : groups[0]
    const rows = rowsFor(next, group)
    if (!rows.some(c => c.series === series)) {
      if (series) notice = 'Выбранной проверки больше нет в каталоге.'
      series = preferred(rows, current).series
      modal = undefined
    }
    if (modal === 'incident' && !current.incidents.some(e => incidentKey(e.opened.id) === eventId)) {
      modal = undefined
      notice = 'Открытый для просмотра инцидент больше не хранится в снимке.'
    } else if (stream && stream.revision !== current.revision && modal && modal !== 'incident') {
      modal = undefined
      notice = 'Ревизия изменилась. Показана текущая проверка.'
    }
  }

  function refresh(period?: Period) {
    clearTimeout(timer)
    if (!document.hidden) void client.refresh(period)
  }
  onMount(() => {
    function stop() {
      clearTimeout(timer)
      client.cancel()
    }
    function visibility() {
      if (document.hidden) stop()
      else refresh()
    }
    visibility()
    document.addEventListener('visibilitychange', visibility)
    return () => {
      stop()
      document.removeEventListener('visibilitychange', visibility)
    }
  })
  async function selectSource(key: string) {
    source = key
    notice = ''
    if (page === 1) {
      page = 0
      await tick()
      document.getElementById('availability-title')?.focus()
    }
  }
  async function showAll() {
    page = 2
    await tick()
    document.getElementById('availability-title')?.focus()
  }
  function selectGroup(id: string) {
    if (group === id || !frame || !stream) return
    group = id
    series = preferred(rowsFor(frame, group), stream).series
  }
  async function selectCheck(id: string, fromHistory = false) {
    modal = undefined
    page = 0
    group = frame?.catalog.get(id)?.service_id ?? group
    series = id
    await tick()
    const detail = document.getElementById('check-detail')
    if (fromHistory) detail?.focus({ preventScroll: true })
    if (fromHistory || matchMedia('(max-width: 970px)').matches) detail?.scrollIntoView({ block: 'nearest' })
  }
  function inspect(event: Incident) {
    eventId = incidentKey(event.opened.id)
    modal = 'incident'
  }
</script>

{#snippet update()}
  <div class="update">
    <div aria-live="polite">
      {#if frame}<b title="Время от начала сценария">Снимок {elapsed(frame.at_s)}</b>{/if}
      <small>{progress || (view.error ? 'Ошибка чтения' : 'Обновлено · каждые 30 с')}</small>
    </div>
    <button class="refresh" onclick={() => refresh()}><RefreshCw class={view.loading ? 'spin' : ''} size={16}/>Обновить</button>
  </div>
{/snippet}

{#snippet warning()}
  {#if view.error}
    <div class="notice error" role="alert">
      <CircleAlert size={18}/><span>{view.error}
        {frame ? `Показан последний корректный снимок (${frame.period === '1h' ? '1 ч' : '24 ч'}), данные могут быть устаревшими.` : 'Снимок недоступен.'}
      </span>
      <button onclick={() => refresh()}>Повторить</button>
    </div>
  {/if}
{/snippet}

{#snippet periods(current: Period)}
  <div class="segments" role="group" aria-label="Окно метрик">
    {#each ['1h', '24h'] as period}
      <button aria-pressed={current === period} onclick={() => refresh(period as Period)}>
        {period === '1h' ? '1 ч' : '24 ч'}
      </button>
    {/each}
  </div>
{/snippet}

<div class="availability">
  <div class="head">
    <h1 id="availability-title" tabindex="-1">{['Доступность сервисов', 'Устройства и пути', 'История инцидентов'][page]}</h1>
    {#if frame && stream}
      <div class="subnav" role="group" aria-label="Доступность">
        {#each tabs as tab, i}
          <button aria-pressed={page === i} onclick={() => page = i}>
            <tab.icon size={16}/>{tab.name}
            {#if i === 2 && stream.incidents.some(e => !e.closed)}
              <span class="number">{stream.incidents.filter(e => !e.closed).length}</span>
            {/if}
          </button>
        {/each}
      </div>
      <label class="source">
        {#if stream.key.path === 'output'}<Router size={17}/>{:else}<Monitor size={17}/>{/if}
        {device(stream.key)} <small>{stream.key.path.toUpperCase()}</small><ChevronDown size={16}/>
        <select aria-label="Источник" value={source} onchange={e => selectSource(e.currentTarget.value)}>
          {#each [...frame.streams.values()] as s (streamKey(s.key))}
            <option value={streamKey(s.key)}>{device(s.key)} · {s.key.path.toUpperCase()} · {s.key.probe_id}</option>
          {/each}
        </select>
      </label>
    {:else}
      {@render update()}
    {/if}
  </div>
  {#if notice}<div class="notice" role="status">{notice} <button onclick={() => notice = ''}>Скрыть</button></div>{/if}
  {@render warning()}
  {#if frame && stream && check}
    {@const [tone, lead, description] = summary(frame, stream, group)}
    {@const Icon = tone === 'degraded' ? TriangleAlert : tone === 'stale' ? Clock3 : Activity}
    {@const row = stream.series[series]}
    <section class="card banner">
      <div class="headline">
        <span class="tile {tone}"><Icon size={25}/></span>
        <div>
          <h2>{lead}</h2>
          <p>{description}</p>
          <div class="caption">
            MOCK · {frame.scenario} {frame.finished ? '· сценарий завершён' : ''} · {stream.key.probe_id}
            · {freshness[stream.freshness]}{stream.last ? ` · Последний замер ${elapsed(stream.last.received_at)}` : ''}
          </div>
        </div>
      </div>
      {@render update()}
    </section>
    {#key frame.run_id}
      {#if page === 0}
        <div class="check-grid">
          <Matrix {frame} {stream} {group} {series} {selectGroup} {selectCheck}/>
          <Detail {frame} {stream} {check} {periods} show={kind => modal = kind}/>
        </div>
      {:else if page === 1}
        <Devices {frame} {selectSource}/>
      {/if}
      {#if page !== 1}
        <HistoryList {frame} {stream} {inspect} all={page === 2} {showAll}/>
      {/if}
      {#if modal}
        <Modal close={() => modal = undefined}
          heading={modal === 'graph' ? 'График доступности' : modal === 'raw' ? 'Данные проверки' : 'Инцидент'}>
          {@render warning()}
          <p class="caption">{device(stream.key)} · {stream.key.path.toUpperCase()} · Снимок {elapsed(frame.at_s)}
            {progress ? ` · ${progress}` : ''}</p>
          {#if modal === 'incident' && incident}
            <Evidence {frame} {stream} {incident} go={id => selectCheck(id, true)}/>
          {:else if modal === 'raw'}
            <pre>{JSON.stringify({ key: stream.key, revision: stream.revision, check, ...row }, null, 2)}</pre>
          {:else if modal === 'graph'}
            <Graph {frame} {stream} {check} {periods}/>
          {/if}
        </Modal>
      {/if}
    {/key}
    <footer>
      <span><Layers size={15}/>Ревизия {stream.revision} · Всего циклов: {frame.cycles}</span>
      <span>Время от начала сценария · MOCK</span>
    </footer>
  {:else if view.loading}
    <div class="loading" role="status"><LoaderCircle class="spin"/>Чтение локального снимка…</div>
  {/if}
</div>
