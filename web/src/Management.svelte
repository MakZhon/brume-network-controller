<script lang="ts">
  import { onMount } from 'svelte'
  import { RefreshCw, History, GitCompare, LockKeyhole } from '@lucide/svelte'
  import { compare } from './internet'
  import Differences from './Differences.svelte'
  import Editor from './draft/Editor.svelte'
  let editing = $state(false)
  let visited = $state(false)
  import { management, outcomes, StandError, type Preview, type Report, type Revision } from './management'

  let input = $state('')
  let token = $state('')
  let report = $state.raw<Report>()
  let preview = $state.raw<Preview>()
  let busy = $state(false)
  let error = $state('')
  let message = $state('')
  let readId = 0
  let reading = false
  const stand = $derived(report?.state)
  const pending = $derived(stand?.pending)
  const remaining = $derived(Math.ceil((report?.remaining_ms ?? 0) / 1000))

  function logout() {
    visited = editing = false
    readId++
    token = input = message = error = ''
    report = preview = undefined
  }
  function failure(e: unknown) {
    if (e instanceof StandError && e.status === 401) {
      logout()
      error = 'Проверьте токен. После перезапуска нужен новый.'
    } else if (e instanceof StandError && e.status === 503) {
      error = 'Конфликт хранилища. Запись недоступна. Сохраните данные и проверьте их по инструкции M3C.'
    } else {
      error = 'Нет связи с локальным API. Состояние и остаток времени не подтверждены.'
    }
  }
  async function read() {
    if (!token) return
    const id = ++readId
    reading = true
    try {
      const data: Report = await management(token)
      if (id !== readId) return
      if (preview && preview.generation !== data.state.generation) {
        preview = undefined
        message = 'Состояние изменилось. Сравните версии заново.'
      }
      report = data
      if (data.state.pending) editing = false
      error = ''
    } catch (e) {
      if (id === readId) failure(e)
    } finally {
      if (id === readId) reading = false
    }
  }
  async function login() {
    busy = true
    token = input.trim()
    input = ''
    await read()
    busy = false
  }
  async function send(action: 'preview' | 'apply' | 'confirm' | 'rollback', body: object) {
    if (busy || error) return
    busy = true
    readId++
    preview = undefined
    message = ''
    try {
      const data = await management(token, action, body)
      if (action === 'preview') preview = data
    } catch (e) {
      if (e instanceof StandError && e.status === 401) failure(e)
      else message = e instanceof StandError && e.status === 409
        ? 'Действие отклонено. Проверьте журнал и сравните версии заново.'
        : 'Ответ не получен или запрос отклонён. Проверьте состояние и журнал перед повтором.'
    } finally {
      await read()
      busy = false
    }
  }
  function apply(p: Preview) {
    if (window.confirm(`Локальный стенд: ${p.from.id} (${p.from.sha256}) → ${p.to.id} (${p.to.sha256}). Заменить весь файл на стенде? Без решения «Оставить» через ${p.window_ms / 1000} с вернётся исходная версия. Brume не изменяется.`)) {
      void send('apply', { plan: p.plan })
    }
  }
  onMount(() => {
    function poll() { if (token && !busy && !reading && !document.hidden) void read() }
    const timer = setInterval(poll, 1000)
    document.addEventListener('visibilitychange', poll)
    return () => {
      clearInterval(timer)
      document.removeEventListener('visibilitychange', poll)
      logout()
    }
  })
</script>

{#snippet revision(r: Revision)}
  <details class="revision">
    <summary>{r.id} · <code>{r.sha256.slice(0, 12)}…</code></summary>
    <code>{r.sha256}</code>
  </details>
{/snippet}

<div class="title-row">
  <h1>{editing ? 'Сервисы и стратегии' : 'Стратегии → Управление'}</h1>
  {#if report}
    <button class="refresh" onclick={()=>{visited=true; editing=!editing}} disabled={busy || !!pending}><GitCompare size={16}/>{editing ? 'Управление' : 'Редактор сервисов'}</button>
    {#if !editing}<button class="refresh" onclick={read} disabled={busy}><RefreshCw size={16}/>Обновить</button>{/if}
    <button onclick={logout} disabled={busy}>Выйти</button>
  {/if}
</div>
{#if report}
  <div hidden={!editing}>{#if editing || visited}<Editor {token} active={editing}/>{/if}</div>
{/if}
<div hidden={editing && !pending}>
<p class="notice"><strong>Локальный стенд · Brume не изменяется</strong> · Движок имитируется</p>
{#if error}<p role="alert" class="notice error">{error}</p>{/if}
{#if message}<p role="status" class="notice">{message}</p>{/if}
{#if !report || !stand}
  <section class="card">
    <h2><LockKeyhole/>Вход на стенд</h2>
    <p>Прочитайте токен в терминале: <code>cat local/m3c/token</code>. Он действует до перезапуска программы.</p>
    <form autocomplete="off" onsubmit={e => { e.preventDefault(); void login() }}>
      <label>Локальный токен <input type="password" autocomplete="off" required bind:value={input}/></label>
      <button class="refresh" disabled={busy}>Войти</button>
    </form>
  </section>
{:else}
  <section class="card">
    <h2>{error ? 'Последний снимок' : 'На стенде'} · поколение {stand.generation}</h2>
    <div class="versions">
      <div>Записано {@render revision(stand.active)}</div>
      <div>Подтверждено {@render revision(stand.confirmed)}</div>
      {#if stand.previous}<div>Предыдущая подтверждённая {@render revision(stand.previous)}</div>{/if}
    </div>
    {#if stand.history[0]}<p>Последнее решение: <strong>{outcomes[stand.history[0].outcome]}</strong></p>{/if}
  </section>
  {#if pending}
    {@const op = { id: pending.id, generation: pending.generation }}
    <section class="card">
      <h2>{pending.stage === 'waiting' ? 'Ожидает решения' : 'Подготовка и проверка'}</h2>
      <div class="versions">
        <div>База возврата {@render revision(pending.from)}</div>
        <div>Кандидат {@render revision(pending.to)}</div>
      </div>
      {#if !error}
        <p>{remaining ? `До возврата: ${remaining} с` : 'Срок истёк. Сервер ещё не подтвердил возврат.'}</p>
        {#if pending.stage === 'waiting'}
          {#if remaining}
            <p>Локальная проверка пройдена: указатель, SHA-256 и разбор групп. «Оставить» сохранит выбор после перезапуска.</p>
          {:else}
            <p>Подтверждение закрыто. Можно вернуть последнюю подтверждённую версию вручную.</p>
          {/if}
          {#key pending.id}
            <div class="actions">
              <button class="refresh" disabled={busy || !remaining} onclick={() => send('confirm', op)}>Оставить</button>
              <button disabled={busy} onclick={() => send('rollback', op)}>Вернуть сейчас</button>
            </div>
          {/key}
        {/if}
      {/if}
    </section>
  {:else}
    <section class="card">
      <h2><GitCompare/>Сравнить и сменить версию</h2>
      <p>SHA-256 охватывает только файл .args. Lua, списки и версия движка не проверяются.</p>
      {#if report.catalog.warnings.length}<p class="notice">Не все файлы доступны. Проверьте каталог, тип, размер и лимит 16 копий.</p>{/if}
      <div class="actions">
        {#each report.catalog.copies as c (c.id)}
          <button disabled={busy || !!error || c.parse === 'unavailable'}
            onclick={() => send('preview', { source: 'candidate', id: c.id })}>
            {c.id} · {c.sha256.slice(0, 12)} {c.parse === 'unavailable' ? '· Ошибка разбора' : c.parse === 'partial' ? '· Видны не все параметры' : ''}
          </button>
        {/each}
        {#if stand.previous}
          <button disabled={busy || !!error} onclick={() => send('preview', { source: 'previous' })}>Вернуться к предыдущей версии</button>
        {/if}
      </div>
      {#if preview}
        {@const p = preview}
        {@const rows = compare(p.from, p.to).fields}
        <div class="versions">
          <div>Было {@render revision(p.from)}</div>
          <div>Станет {@render revision(p.to)}</div>
        </div>
        {#if p.from.parse === 'partial' || p.to.parse === 'partial'}<p class="notice">Видны не все параметры</p>{/if}
        {#if !p.plan}<p>Уже выбрано</p>
        {:else}
          {#if rows.length}<Differences {rows}/>{:else}<p>Хеши различаются, видимые группы совпадают.</p>{/if}
          <p>Автоматический возврат через {p.window_ms / 1000} с без подтверждения.</p>
          <button class="refresh" disabled={busy || !!error} onclick={() => apply(p)}>Применить на стенде</button>
        {/if}
      {/if}
    </section>
  {/if}
  <section class="card">
    <h2><History/>Журнал операций</h2>
    {#each stand.history as event (event.operation.id)}
      <details>
        <summary>{new Date(event.at_ms).toLocaleString('ru-RU')} · {event.operation.from.id} → {event.operation.to.id} · {outcomes[event.outcome]}</summary>
        <p>Операция {event.operation.id} · поколение {event.operation.generation}</p>
        {@render revision(event.operation.from)}
        {@render revision(event.operation.to)}
      </details>
    {:else}<p>Пока нет завершённых операций.</p>{/each}
  </section>
{/if}

</div>
<style>
  @media(max-width:700px){
    .title-row h1 {grid-column:1/-1;margin-bottom:8px}
    .title-row {grid-template-columns:auto auto;gap:10px}
  }
  .card { margin: var(--gap) 0; overflow-wrap: anywhere }
  form, .actions, .versions { display:flex; gap:16px; align-items:center; flex-wrap:wrap; margin:18px 0 }
  .versions { align-items:flex-start; gap:24px }
  .versions div { flex:1 1 210px; min-width:0 }
  input, .actions button:not(.refresh) { border:1px solid #d5d9e7; padding:10px; border-radius:8px; background:white }
  .actions button:not(.refresh), summary { color:#5740ce; cursor:pointer }
  button:disabled { opacity:.55; cursor:default }
  details { margin:12px 0; font-size:14px }
  .revision { font-weight:600 }
  code { overflow-wrap:anywhere }
</style>
