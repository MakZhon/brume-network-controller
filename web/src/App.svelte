<script lang="ts">
  import { onMount } from 'svelte'
  import {
    AlertCircle, ChevronDown, FlaskConical, History, LayoutDashboard,
    LockKeyhole, RefreshCw, Server, Clock3, LoaderCircle, Activity, Globe, Layers,
  } from '@lucide/svelte'
  import { current, loadStatus, scenarios, type Scenario, type Snapshot } from './api'
  import { sitePollMs, type LiveFrame, type SiteFrame } from './monitoring/contract'
  import Live from './Live.svelte'
  import Internet from './Internet.svelte'
  import Strategies from './Strategies.svelte'
  import Management from './Management.svelte'
  import { engineLabel, queueLabel, time } from './display'
  import Overview from './Overview.svelte'
  import System from './System.svelte'
  import Availability from './monitoring/Availability.svelte'
  import './style.css'

  const tabs = [
    { name: 'Обзор', icon: LayoutDashboard, title: 'Обзор сети' },
    { name: 'Доступность', icon: Activity, title: 'Доступность сервисов' },
    { name: 'Система', icon: Server, title: 'Система' },
    { name: 'Журнал', icon: History, title: 'Журнал снимков' },
  ]
  let tab = $state(0)
  let managing = $state(false)
  let showStrategies = $state(false)
  let visitedStrategies = $state(false)
  let manualRead = $state(0)
  let scenario = $state<Scenario>('running')
  let snapshot = $state<Snapshot>()
  let live = $state<LiveFrame | SiteFrame>()
  let loading = $state(false)
  let error = $state('')

  // A click can share a pending poll. Only the initial load and explicit
  // actions should change the button, since disabling it also removes focus.
  let inFlight = false
  function refresh() {
    loading = true
    void readSnapshot()
  }

  async function readSnapshot() {
    if (inFlight) return
    inFlight = true
    if (scenario !== snapshot?.scenario) snapshot = undefined
    try {
      const data = !snapshot && scenario === 'running' ? await current() : await loadStatus(scenario)
      if (live && live.source !== data.source) throw new Error('Источник изменился')
      if (data.source === 'manage-local') {
        managing = true
        return
      }
      error = ''
      if (data.source === 'mock') {
        live = undefined
        snapshot = data
      } else {
        if (data.source === 'internet' && loading) manualRead++
        live = data
        snapshot = undefined
      }
    } catch {
      error = 'Не удалось получить снимок. Проверьте локальный API на 127.0.0.1 и повторите запрос.'
    } finally {
      inFlight = false
      loading = false
    }
  }

  onMount(refresh)

  const pollMs = $derived(snapshot || managing ? 0 : live?.source === 'internet' ? sitePollMs(live.data) : 1500)
  $effect(() => {
    if (!pollMs) return
    function poll() {
      if (!document.hidden) void readSnapshot()
    }
    const timer = setInterval(poll, pollMs)
    document.addEventListener('visibilitychange', poll)
    return () => {
      clearInterval(timer)
      document.removeEventListener('visibilitychange', poll)
    }
  })
</script>

<svelte:head>
  <title>Brume Network Controller{live?.source === 'internet' ? ' · Интернет' : live ? live.source === 'lab' ? ' · Loopback' : ' · OpenWrt' : snapshot ? ' · MOCK' : ''}</title>
</svelte:head>

<header>
  <div class="container header-content">
    <div class="brand">
      <svg width="37" height="40" viewBox="0 0 38 40" fill="none" aria-hidden="true">
        <path d="M2 25 19 34 36 25V30L19 39 2 30Z" fill="#9283fa"/>
        <path d="M2 17 19 26 36 17V22L19 31 2 22Z" fill="#7562f3"/>
        <path d="M2 10 19 1 36 10V14L19 23 2 14Z" fill="#5a45df"/>
        <path d="M2 10 19 1 36 10 19 19Z" fill="#7864ff"/>
        <path d="M12 10 19 6.3 26 10 19 13.7Z" fill="white"/>
      </svg>
      <span>Brume</span><span class="byline">Network Controller</span>
    </div>
    <nav aria-label="Разделы">
      {#if managing}
        <span style="display:flex;align-items:center;gap:8px"><Layers size={17}/> Стратегии</span>
      {:else if live?.source === 'internet'}
        <button aria-current={!showStrategies ? 'page' : undefined} onclick={() => showStrategies = false}>
          <Globe size={17}/>Интернет
        </button>
        <button aria-current={showStrategies ? 'page' : undefined}
          onclick={() => { visitedStrategies = true; showStrategies = true }}>
          <Layers size={17}/>Стратегии
        </button>
      {:else}
      {#each tabs as item, i}
        <button aria-current={tab === i ? 'page' : undefined} onclick={() => tab = i}>
          <item.icon size={17} />{item.name}
        </button>
      {/each}
      {/if}
    </nav>
    <div class="mode">
      {#if managing}
        <span class="mock"><FlaskConical size={16}/> Стенд</span>
      {:else}
      <span class="lock"><LockKeyhole size={15} />Только чтение</span>
      {#if live?.source === 'internet'}
        <span class="mock">Linux / WSL · IPv4</span>
      {:else if live}
        <span class="mock">{live.source === 'lab' ? 'Локальный стенд' : 'OpenWrt'}</span>
      {:else if !snapshot}
        <span>Подключение…</span>
      {:else if tab === 1}
        <span class="mock"><FlaskConical size={16}/> MOCK</span>
      {:else}
        <label class="mock">
          <FlaskConical size={16}/> MOCK <ChevronDown size={14}/>
          <select aria-label="Сценарий MOCK" title="Выберите тестовый снимок" disabled={loading}
            value={scenario} onchange={(e) => { scenario = e.currentTarget.value as Scenario; void refresh() }}>
            {#each Object.entries(scenarios) as [id, label]}
              <option value={id}>{label}</option>
            {/each}
          </select>
        </label>
      {/if}
      {/if}
    </div>
  </div>
</header>

<main class="container">
  {#if managing}
    <Management/>
  {:else if live?.source === 'internet'}
    {#key live.run_id}
      <div hidden={showStrategies}>
        <Internet frame={live} {error} {loading} {refresh} {manualRead} active={!showStrategies}/>
      </div>
      {#if visitedStrategies}
        <div hidden={!showStrategies}>
          <Strategies run={live.run_id} {error} {loading} {refresh}/>
        </div>
      {/if}
    {/key}
  {:else if live}
    <Live frame={live} {tab} {error} {loading} {refresh}/>
  {:else if tab === 1 && snapshot}
    <Availability />
  {:else}
    {@render statusPage()}
  {/if}
</main>

{#snippet statusPage()}
  <div class="title-row">
    <h1>{tabs[tab].title}</h1>
    <div class="timestamp" aria-live="polite">
      {#if snapshot}
        <Clock3 size={15}/>
        {error ? 'Последний снимок' : 'Обновлено в'} {time(snapshot.timestamp)}
      {/if}
    </div>
    <button class="refresh" onclick={refresh} disabled={loading}>
      <RefreshCw size={16} class={loading ? 'spin' : ''}/>{loading ? 'Загрузка…' : 'Обновить'}
    </button>
  </div>
  {#if scenario !== 'running'}<p class="notice">MOCK · {scenarios[scenario]}</p>{/if}
  {#if error}
    <p class="notice error" role="alert"><AlertCircle size={18}/>{error}
      {snapshot ? 'Показаны данные предыдущего запроса.' : ''}
    </p>
  {/if}
  {#if snapshot}
    {#if tab === 0}
      <Overview data={snapshot.data} />
    {:else if tab === 2}
      <System data={snapshot.data}/>
    {:else}
      <section class="card journal">
        <h2><History />Запросы к локальному API</h2>
        <p>Последние 32 чтения статуса с момента запуска контроллера. Время указано для запроса, данные взяты из fixtures.</p>
        <div class="table-wrap">
          <table>
            <thead><tr><th>Время</th><th>Сценарий MOCK</th><th>nfqws2</th><th>NFQUEUE</th></tr></thead>
            <tbody>
              {#each snapshot.data.history as event}
                <tr>
                  <td>{new Date(event.timestamp).toLocaleString('ru-RU')}</td>
                  <td>{scenarios[event.scenario]}</td>
                  <td>{engineLabel[event.engine]}</td>
                  <td>{queueLabel[event.firewall]}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </section>
    {/if}
    <footer>
      <span><FlaskConical size={15}/> Источник: MOCK · {scenarios[scenario]}</span>
      <span>Локальный API v1</span>
    </footer>
  {:else if loading}
    <div class="loading" role="status"><LoaderCircle class="spin"/>Чтение локального снимка…</div>
  {/if}
{/snippet}
