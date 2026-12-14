<script lang="ts">
  import { ArrowRight, ChevronRight, CircleAlert, CircleCheck, History, Layers } from '@lucide/svelte'
  import { incidentKey, type Frame, type Incident, type Stream } from './contract'
  import { elapsed, reason, title } from './display'
  let { frame, stream, all, inspect, showAll }: {
    frame: Frame; stream: Stream; all: boolean; inspect: (event: Incident) => void; showAll: () => void
  } = $props()
  let filter = $state(0)
  const list = $derived(all ? stream.incidents.filter(e => !filter || (filter === 1 ? !e.closed : !!e.closed))
    : stream.incidents.slice(0, 2))
</script>

<section class="card history">
  <div class="line">
    <h2><History/>Инциденты {all ? `· ${list.length}` : ''}</h2>
    {#if all}
      <div class="segments" role="group" aria-label="Состояние инцидентов">
        {#each ['Все', 'Открытые', 'Завершённые'] as name, i}
          <button aria-pressed={filter === i} onclick={() => filter = i}>{name}</button>
        {/each}
      </div>
    {:else}
      <button class="link" onclick={() => { filter = 0; showAll() }}>Все события <ArrowRight size={16}/></button>
    {/if}
  </div>
  {#each list as event (incidentKey(event.opened.id))}
    {@const { opened, closed } = event}
    {@const done = closed?.change.event === 'recovered'}
    {@const tone = closed ? done ? 'healthy' : 'info' : 'degraded'}
    {@const Icon = closed ? done ? CircleCheck : Layers : CircleAlert}
    <button class="log-row" onclick={() => inspect(event)}>
      <span class="tile {tone}"><Icon size={19}/></span>
      <span class="log-name">
        <b>{title(frame.catalog.get(opened.id.series)!, true)}</b>
        <small>{elapsed(opened.at_s)} — {closed ? elapsed(closed.at_s) : 'сейчас'} · {reason(opened.change.detail)}</small>
      </span>
      <span class="caption">Ревизия {opened.id.revision}</span>
      <span class="tag {tone}">{closed ? done ? 'Восстановлено' : 'Смена ревизии' : 'Открыт'}</span>
      <ChevronRight size={16}/>
    </button>
  {:else}
    <p class="blank">Нет инцидентов для выбранного потока и фильтра.</p>
  {/each}
</section>
