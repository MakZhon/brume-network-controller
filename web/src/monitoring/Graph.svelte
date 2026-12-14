<script lang="ts">
  import type { Snippet } from 'svelte'
  import type { Check, Frame, Period, Stream } from './contract'
  import { elapsed, percent, title, totals } from './display'
  let { frame, stream, check, periods }: {
    frame: Frame; stream: Stream; check: Check; periods: Snippet<[Period]>
  } = $props()
  const grid = $derived(frame.grid)
  const buckets = $derived(stream.buckets[check.series])
  const bars = $derived(buckets.completed.map((value, i) => {
    const start = grid.from_s + i * grid.interval_s
    const hint = `${elapsed(start)} – ${elapsed(start + grid.interval_s)} · ${percent(value)} · ${totals(value)}`
    return { start, hint, value }
  }))
  let selected = $state<number>()
  const current = $derived(bars.find(bar => bar.start === selected) ?? bars.at(-1))
</script>

<div class="line">
  <strong>{title(check, true)} · Ревизия {stream.revision}</strong>
  {@render periods(frame.period)}
</div>
<p>Завершённые интервалы по {grid.interval_s / 60} мин. Выберите столбец для просмотра.</p>
{#if current}
  <div class="bars">
    {#each bars as bar (bar.start)}
      <button class="column" class:chosen={current === bar} title={bar.hint} aria-label={bar.hint} tabindex="-1"
        onpointerenter={() => selected = bar.start} onclick={() => selected = bar.start}>
        {#if bar.value?.success_percent != null}
          <span class="loss" style:height="{100 - bar.value.success_percent}%"></span>
          <span class="win" style:height="{bar.value.success_percent}%"></span>
        {:else}
          <span class={bar.value ? 'omitted' : 'gap'}></span>
        {/if}
      </button>
    {/each}
  </div>
  <div class="line caption"><span>{elapsed(grid.from_s)}</span><span>{elapsed(grid.current_start_s)}</span></div>
  <input type="range" min={grid.from_s} max={grid.current_start_s - grid.interval_s} step={grid.interval_s}
    aria-label="Интервал графика" aria-valuetext={current.hint} value={current.start}
    oninput={e => selected = e.currentTarget.valueAsNumber}/>
  <div class="graph-hint">{current.hint}</div>
  <div class="key">
    <span class="pass">Успех</span><span class="fail">Сбой</span>
    <span class="unknown">Без оценки</span><span>Пусто — нет замеров</span>
  </div>
{:else}
  <p class="blank">Нет завершённых интервалов.</p>
{/if}
<p>Текущий интервал с {elapsed(grid.current_start_s)} ещё открыт. {totals(buckets.current)}.</p>

<style>
  .bars { display: flex; height: 140px; background: repeating-linear-gradient(#ebedf5 0 1px, transparent 1px 35px) }
  .column { height: 100%; flex: 1; min-width: 0; gap: 0; flex-direction: column; justify-content: end }
  .column span { width: max(1px, 85%); max-width: 53px; border-radius: 2px }
  .chosen { outline: 2px solid var(--accent) }
  .loss { background: #e35a6c }
  .win { background: #12ad88 }
  .omitted { background: #a7afc3; height: 9px }
  .gap { border-bottom: 1px dashed #a7afc3 }
  input { width: 100%; accent-color: var(--accent); margin: 10px 0 }
  .graph-hint { background: #f3f1ff; padding: 12px; font-size: 13px; border-radius: 10px; line-height: 1.6 }
  .key { margin: 10px 0 }
  .key span::before { content: ''; width: 8px; height: 8px; border-radius: 50%; background: var(--mark) }
</style>
