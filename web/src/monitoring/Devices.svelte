<script lang="ts">
  import { ChevronRight, Monitor, Network, Router } from '@lucide/svelte'
  import { streamKey, type Frame } from './contract'
  import { device, elapsed, freshness } from './display'
  let { frame, selectSource }: { frame: Frame; selectSource: (key: string) => void } = $props()
</script>

<section class="card">
  <h2><Network/>Источники</h2>
  <p>FORWARD — путь клиента через роутер. OUTPUT — соединения самого роутера. Выберите поток для разбора.</p>
  {#each [...frame.streams.values()] as s (streamKey(s.key))}
    <button class="log-row" onclick={() => selectSource(streamKey(s.key))}>
      <span class="tile info">
        {#if s.key.path === 'output'}<Router size={18}/>{:else}<Monitor size={18}/>{/if}
      </span>
      <span class="log-name"><b>{device(s.key)}</b>
        <small>{s.key.probe_id} · {s.key.path.toUpperCase()} {s.last ? `· ${elapsed(s.last.received_at)}` : ''}</small>
      </span>
      <span class="caption">Открыто: {s.incidents.filter(e => !e.closed).length}</span>
      <span class="tag {s.freshness}">{freshness[s.freshness]}</span>
      <ChevronRight size={16}/>
    </button>
  {/each}
</section>
