<script lang="ts">
  import { ArrowRight } from '@lucide/svelte'
  import type { Frame, Incident, Stream } from './contract'
  import { elapsed, outcomes, reason, title } from './display'
  let { frame, stream, incident, go }: {
    frame: Frame; stream: Stream; incident: Incident; go: (series: string) => void
  } = $props()
  const id = $derived(incident.opened.id)
</script>

<h3>{title(frame.catalog.get(id.series)!, true)} · Ревизия {id.revision}</h3>
{#if id.revision !== stream.revision}
  <p class="notice">Данные прошлой ревизии. Сейчас действует ревизия {stream.revision}.</p>
{/if}
{#each [incident.opened, incident.closed] as event}
  {#if event}
    <div class="line">
      <strong>
        {#if event.change.event === 'opened'}
          Открытие · {reason(event.change.detail)}
        {:else if event.change.event === 'recovered'}
          Восстановление
        {:else}
          Смена ревизии на {event.change.detail.by} · восстановление не подтверждено
        {/if}
      </strong>
      <span class="caption">{elapsed(event.at_s)} · Цикл {event.seq}</span>
    </div>
    <div class="evidence">
      {#each event.evidence as sample}
        <div>
          <span class="caption">{elapsed(sample.stamp.received_at)}</span>
          <span class="tag {sample.assessed.outcome}">{outcomes[sample.assessed.outcome]}</span>
          {sample.assessed.reason ? reason(sample.assessed.reason) : ''}
        </div>
      {/each}
      <details>
        <summary>Данные перехода · JSON</summary>
        <pre>{JSON.stringify(event, null, 2)}</pre>
      </details>
    </div>
  {:else}
    <p>Инцидент ещё открыт.</p>
  {/if}
{/each}
<button class="link" onclick={() => go(id.series)}>К текущей проверке · Ревизия {stream.revision}<ArrowRight size={16}/></button>
