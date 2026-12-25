<script lang="ts">
  import { onMount } from 'svelte'
  import { routerSites } from './api'
  import { sitePollMs } from './monitoring/contract'
  import Internet from './Internet.svelte'

  let { run, linux }: { run: string; linux: boolean } = $props()
  let frame = $state.raw<Awaited<ReturnType<typeof routerSites>>>()
  let error = $state('')
  let busy = false
  const cancel = new AbortController()
  const delay = $derived(frame?.data ? sitePollMs(frame.data) : frame ? 0 : 1500)
  const reasons: Record<string, string> = {
    no_roots: 'Не удалось прочитать /etc/ssl/certs/ca-certificates.crt или /etc/ssl/cert.pem.',
    invalid_roots: 'В системном файле CA нет допустимых корневых сертификатов.',
    'config unavailable': 'Файл BNC_SITES недоступен.',
    'invalid JSON or fields': 'Некорректный JSON или поля BNC_SITES.',
  }
  export async function refresh() {
    if (busy) return
    busy = true
    try {
      frame = await routerSites(run, cancel.signal)
      error = ''
    } catch {
      error = 'Не удалось прочитать снимок сайтов.'
    } finally {
      busy = false
    }
  }
  onMount(() => {
    void refresh()
    return () => cancel.abort()
  })
  $effect(() => {
    if (!delay) return
    const poll = () => { if (!document.hidden) void refresh() }
    const timer = setInterval(poll, delay)
    document.addEventListener('visibilitychange', poll)
    return () => {
      clearInterval(timer)
      document.removeEventListener('visibilitychange', poll)
    }
  })
</script>

<div class="sites">
  {#if frame?.data}
    {#if linux}<p>Источник OUTPUT — локальная система Linux. Сбор на Brume не подтверждён.</p>{/if}
    <Internet frame={{ source: 'openwrt', data: frame.data }} {error} loading={false} {refresh} active={false} manualRead={0}/>
  {:else}
    <section class="card">
      <h2>Сайты с Brume · OUTPUT</h2>
      {#if error}<p role="alert">{error}</p>
      {:else if frame?.error}<p role="alert">Проверки недоступны: {reasons[frame.error] ?? frame.error}</p>
      {:else if frame?.state === 'disabled'}<p>Проверки отключены. BNC_SITES не задан.</p>
      {:else}<p>Ожидание снимка сайтов…</p>{/if}
    </section>
  {/if}
</div>

<style>
  .sites { margin-block: var(--gap) }
</style>
