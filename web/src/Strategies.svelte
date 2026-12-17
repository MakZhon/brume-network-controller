<script lang="ts">
  import { onMount } from 'svelte'
  import { Copy, GitCompare, Layers, RefreshCw } from '@lucide/svelte'
  import { strategies } from './api'
  import { compare, filters, hostlist } from './internet'
  import Trials from './Trials.svelte'
  import type { Registry, Strategy } from './monitoring/contract'

  let { run, error, loading, refresh }: {
    run: string; error: string; loading: boolean; refresh: () => void
  } = $props()
  let registry = $state.raw<Registry>()
  let failed = $state(false)
  let service = $state('')
  let worked = $state(false)
  let from = $state(''), to = $state('')
  let copied = $state(''), fallback = $state('')
  const warnings = {
    directory: 'Не удалось прочитать каталог стратегий. Проверьте права и отсутствие символических ссылок.',
    file: 'Некоторые копии пропущены. Проверьте имена, тип, права и размер файлов (до 128 КиБ).',
    labels: 'Часть меток или весь labels.json отклонены. Проверьте формат, даты, номера групп и размер (до 64 КиБ).',
    limit: 'Показаны первые 16 копий по идентификатору.',
  }
  const parse = { recognized: 'Группы распознаны', partial: 'Частичный разбор', unavailable: 'Разбор недоступен' }
  const copies = $derived(registry?.copies ?? [])
  const services = $derived([...new Set(copies.flatMap(c =>
    Object.values(c.labels.groups).flatMap(g => g.service ? [g.service] : [])))].sort())
  const visible = $derived(copies.filter(c => (!worked || c.labels.worked_on)
    && (!service || Object.values(c.labels.groups).some(g => g.service === service))))
  const left = $derived(visible.find(c => c.id === from) ?? visible.find(c => c.labels.worked_on) ?? visible[0])
  const right = $derived(visible.find(c => c.id === to && c !== left)
    ?? visible.find(c => c.sha256 !== left.sha256) ?? visible.find(c => c !== left))

  const controller = new AbortController()
  async function load() {
    failed = false
    try {
      const data = await strategies(run, controller.signal)
      if (!controller.signal.aborted) registry = data
    } catch {
      if (!controller.signal.aborted) failed = true
    }
  }
  onMount(() => {
    void load()
    return () => controller.abort()
  })

  async function copyHash(c: Strategy) {
    copied = fallback = ''
    try {
      await navigator.clipboard.writeText(c.sha256)
      copied = c.id
    } catch {
      fallback = c.id
    }
  }
</script>

<div class="title-row">
  <h1>Стратегии</h1>
  <span class="timestamp">Локальные копии · nfqws2</span>
  <button class="refresh" onclick={refresh} aria-busy={loading} title="Проверить, сменился ли запуск контроллера">
    <RefreshCw size={16} class={loading ? 'spin' : ''}/>Обновить
  </button>
</div>
{#if error}<p class="notice error" role="alert">{error}</p>{/if}
{#if failed}
  <p class="notice error" role="alert">Не удалось прочитать реестр. <button onclick={load}>Повторить</button></p>
{:else if !registry}
  <p>Загрузка реестра…</p>
{:else}
  {#each registry.warnings as code}<p class="notice">{warnings[code]}</p>{/each}
  {#if !copies.length}
    <section class="card">
      <h2><Layers/>Пока нет локальных копий</h2>
      <p>В корне проекта создайте <code>local/strategies/</code> и положите туда сохранённые копии
        <code>&lt;id&gt;.args</code>, по одной на версию. Для id используйте 1–48 латинских букв, цифр, дефисов или подчёркиваний.</p>
      <p>По желанию добавьте <code>labels.json</code> с метками по SHA-256. Перезапустите <code>make internet</code> и обновите страницу.</p>
    </section>
  {:else}
    <p>Снимок каталога <code>local/strategies/</code> при запуске. SHA-256 относится только к файлу .args.
      Локальная копия не подтверждает, что эта версия используется на роутере.</p>
    <div class="controls">
      <label>Сервис
        <select bind:value={service}>
          <option value="">Все сервисы</option>
          {#each services as s}<option value={s}>{s}</option>{/each}
        </select>
      </label>
      <label><input type="checkbox" bind:checked={worked}/>Работали по моей отметке</label>
      <span class="timestamp">Копий: {visible.length} · Ревизий: {new Set(visible.map(c => c.sha256)).size}</span>
    </div>
    {#if left && right}
      {@const diff = compare(left, right)}
      <section class="card">
        <div class="panel-top">
          <h2><GitCompare/>Сравнение по порядку групп</h2>
          <div class="controls">
            <label>Было
              <select value={left.id} onchange={e => from = e.currentTarget.value}>
                {#each visible as c}<option value={c.id}>{c.id}</option>{/each}
              </select>
            </label>
            <label>Стало
              <select value={right.id} onchange={e => to = e.currentTarget.value}>
                {#each visible as c}<option value={c.id} disabled={c === left}>{c.id}</option>{/each}
              </select>
            </label>
          </div>
        </div>
        <p>SHA-256: <code>{left.sha256.slice(0, 12)}</code> → <code>{right.sha256.slice(0, 12)}</code> ·
          {left.sha256 === right.sha256 ? 'Файлы совпадают' : 'Хеши различаются'}</p>
        {#if !diff.available}
          <p>Сравнение групп недоступно: не удалось разобрать один из файлов.</p>
        {:else if diff.fields.length}
          {@render differences(diff.fields)}
        {:else if left.sha256 !== right.sha256}
          <p>Файлы различаются за пределами показанных полей</p>
        {/if}
        {#if diff.labels.length}
          <h3>Различия ручных меток</h3>
          {@render differences(diff.labels)}
        {:else}<p>Ручные метки совпадают.</p>{/if}
      </section>
    {/if}
  {/if}
  <Trials {run} {left} {right}/>
  {#if copies.length}
    {#each visible as c (c.id)}
      {@const same = copies.filter(other => other !== c && other.sha256 === c.sha256)}
      <section class="card">
        <div class="panel-top">
          <h2><Layers/>{c.id}</h2>
          <button class="hash" title="Скопировать полный SHA-256" onclick={() => copyHash(c)}>
            <Copy size={15}/>SHA-256 · {c.sha256.slice(0, 12)}… {copied === c.id ? 'Скопировано' : ''}
          </button>
        </div>
        {#if fallback === c.id}<p>Скопируйте вручную: <code>{c.sha256}</code></p>{/if}
        <p>Локальная копия · {c.engine} · {parse[c.parse]}
          {#if c.labels.engine_version} · Версия (вручную): {c.labels.engine_version}{/if}
          {#if same.length} · Совпадает с: {same.map(other => other.id).join(', ')}{/if}
        </p>
        {#if c.labels.worked_on}
          <strong>Работала по отметке владельца · {c.labels.worked_on}</strong>
        {:else}<span class="timestamp">Нет подтверждения</span>{/if}
        {#if c.groups.length}
          <div class="table-wrap">
            <table aria-label={`Группы: ${c.id}`}>
              <thead><tr><th>Группа</th><th>Фильтры</th><th>Hostlist</th><th>Сервис · вручную</th><th>Назначение · вручную</th></tr></thead>
              <tbody>
                {#each c.groups as g (`${c.sha256}:${g.number}`)}
                  {@const label = c.labels.groups[g.number]}
                  <tr><th scope="row">№{g.number}</th><td>{filters(g)}</td><td>{hostlist(g)}</td>
                    <td>{label?.service ?? '—'}</td><td>{label?.purpose ?? '—'}</td></tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </section>
    {:else}
      <p>Нет копий с выбранными метками.</p>
    {/each}
    <footer><span>Фильтр UDP не подтверждает HTTP/3. Содержимое списков, Lua и бинарника не проверяется.</span></footer>
  {/if}
{/if}

{#snippet differences(rows: ReturnType<typeof compare>['fields'])}
  <div class="table-wrap">
    <table>
      <thead><tr><th>Изменения</th><th>Было</th><th>Стало</th></tr></thead>
      <tbody>
        {#each rows as row}
          <tr><th scope="row">{row.field}</th><td>{row.before}</td><td>{row.after}</td></tr>
        {/each}
      </tbody>
    </table>
  </div>
{/snippet}

<style>
  .card { margin: var(--gap) 0; overflow-wrap: anywhere }
  .controls, label { display: flex; align-items: center; flex-wrap: wrap; gap: 16px }
  label { gap: 8px; cursor: pointer; font-weight: 550 }
  select { position: static; opacity: 1; width: auto; max-width: min(230px, 70vw);
    padding: 8px 10px; border: 1px solid #d5d9e7; background: white; border-radius: 8px }
  input { accent-color: var(--accent); height: 16px; width: 16px; margin: 0 }
  h3 { font-size: 14px; margin: 18px 0 0 }
  .panel-top { flex-wrap: wrap }
  .hash { font: 13px monospace; color: #5740ce }
  th, td { padding: 11px 16px 11px 0; font-size: 13px; white-space: normal; min-width: 90px }
  td { min-width: 130px }
  .card > :last-child { margin-bottom: 0 }
</style>
