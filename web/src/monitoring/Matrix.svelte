<script lang="ts">
  import { Ban, Check, Globe, Minus, X } from '@lucide/svelte'
  import { capability, columns, elapsed, outcomes, points, protocol, reason, rowsFor, service, services } from './display'
  import type { Frame, Sample, Stream } from './contract'
  import CheckIcon from './CheckIcon.svelte'
  import Status from './Status.svelte'

  let { frame, stream, group, series, selectGroup, selectCheck }: {
    frame: Frame; stream: Stream; group: string; series: string
    selectGroup: (name: string) => void; selectCheck: (id: string) => void
  } = $props()
  const stamps = $derived(columns(stream))
  const icons = { pass: Check, fail: X, unknown: Minus, unsupported: Ban }
  const labels = Object.keys(icons) as (keyof typeof icons)[]
</script>

{#snippet mark(outcome: Sample['assessed']['outcome'], label: string, context = '')}
  {@const Icon = icons[outcome]}
  <span class="mark {outcome}" class:past={!!context} role="img" aria-label={label} title={label}><Icon size={15}/></span>
{/snippet}

<section class="card matrix" aria-label="Матрица проверок">
  <div class="services" role="group" aria-label="Сервисы">
    {#each services(frame) as id (id)}
      <button onclick={() => selectGroup(id)} aria-pressed={group === id}>
        {#if id === 'youtube'}
          <svg width="22" height="22" viewBox="0 0 24 24" aria-hidden="true">
            <rect y="4" width="24" height="16" rx="5" fill="#f43142"/><path d="M10 8.5v7l6-3.5z" fill="white"/>
          </svg>
        {:else if id === 'discord'}
          <svg width="22" height="22" viewBox="0 0 24 24" aria-hidden="true">
            <path fill="#5865f2" d="M5 4.7 9 3.5l.8 1.6q2.2-.4 4.4 0l.9-1.6 4 1.2q4 5 4.1 12.2a17 17 0 0 1-5.7 3.1l-1.4-2.2 2-1.1-.6-.5a13 13 0 0 1-11 0l-.6.5 2 1.1L6.5 20a17 17 0 0 1-5.7-3.1Q1 9.5 5 4.7Z"/>
            <ellipse fill="white" cx="8.3" cy="12.2" rx="1.8" ry="2.2"/><ellipse fill="white" cx="15.7" cy="12.2" rx="1.8" ry="2.2"/>
          </svg>
        {:else}<Globe size={19}/>{/if}
        {service(id)}
      </button>
    {/each}
  </div>
  <div class="matrix-row times">
    <span>Проверка</span>
    {#each stamps as stamp}
      <span class:long={stamp && stamp.received_at >= 3600}>{stamp ? elapsed(stamp.received_at) : ''}</span>
    {/each}
    <span>Статус</span>
  </div>
  {#each rowsFor(frame, group) as c (c.series)}
    {@const marks = points(stream, c.series)}
    <button class="matrix-row" class:shared={c.service_id === null} aria-pressed={series === c.series}
      aria-controls="check-detail" onclick={() => selectCheck(c.series)}>
      <span class="row-name" title={c.check_id}>
        <CheckIcon name={c.capability}/>{capability(c)}
        {#if c.service_id && c.expected_protocol}<small>{protocol(c.expected_protocol)}</small>{/if}
      </span>
      {#each stamps as stamp}
        {@const point = stamp && marks.get(stamp.seq)}
        {#if stamp && point && point.sample.stamp.received_at === stamp.received_at}
          {@const result = point.sample.assessed}
          {@render mark(result.outcome, [elapsed(stamp.received_at), outcomes[result.outcome],
            result.reason && reason(result.reason), point.context].filter(Boolean).join(' · '), point.context)}
        {:else}<span></span>{/if}
      {/each}
      <Status row={stream.series[c.series]}/>
    </button>
  {/each}
  <div class="key">
    {#each labels as item}
      <span>{@render mark(item, outcomes[item])}{outcomes[item]}</span>
    {/each}
    <span class="archive">Пунктир — вне окна</span>
  </div>
</section>
