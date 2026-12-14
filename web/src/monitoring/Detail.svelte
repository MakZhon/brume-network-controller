<script lang="ts">
  import { Brackets, ChartNoAxesColumn, Info } from '@lucide/svelte'
  import type { Snippet } from 'svelte'
  import type { Check, Frame, Period, Stream } from './contract'
  import { elapsed, lastResult, method, outcomes, percent, protocol, reason, title, totals } from './display'
  import CheckIcon from './CheckIcon.svelte'
  import Status from './Status.svelte'

  let { frame, stream, check, periods, show }: {
    frame: Frame; stream: Stream; check: Check
    periods: Snippet<[Period]>; show: (kind: 'raw' | 'graph') => void
  } = $props()
  const row = $derived(stream.series[check.series])
  const raw = $derived(row.latest?.raw)
  const buckets = $derived(stream.buckets[check.series])
  const total = $derived(buckets.completed_total)
  const pct = $derived(total?.success_percent)
</script>

<section class="card check-detail" id="check-detail" tabindex="-1">
  <div class="line">
    <h2><CheckIcon name={check.capability}/>{title(check)}</h2>
    <Status {row}/>
  </div>
  <p>{lastResult(row)}
    {#if row.status === 'stale'}Текущее состояние неизвестно.{/if}
    {#if row.active && !row.recovery_streak}Инцидент открыт.{/if}
    {#if row.latest?.assessed.outcome === 'fail' && row.window.length}
      Сбоев в окне: {row.window.filter(s => s.assessed.outcome === 'fail').length} из {row.window.length}.
    {/if}
  </p>
  <div class="stats">
    <div class="line"><strong>Успешные проверки</strong>{@render periods(frame.period)}</div>
    <div class="numbers">
      <div class="donut">
        <svg viewBox="0 0 94 94" fill="none" stroke-width="9" aria-hidden="true">
          <circle cx="47" cy="47" r="41" stroke={pct == null ? '#eaecf5' : '#e35a6c'}/>
          {#if pct != null}
            <circle cx="47" cy="47" r="41" pathLength="100" stroke="#12ad88" stroke-dasharray={`${pct} 100`}/>
          {/if}
        </svg>
        <b class:unrated={pct == null}>{percent(total)}</b>
      </div>
      <div class="totals">
        <div class="pass">Успешно <b>{total?.pass ?? '—'}</b></div>
        <div class="fail">Сбои <b>{total?.fail ?? '—'}</b></div>
        <div class="unknown">Без оценки <b>{total?.skipped ?? '—'}</b></div>
      </div>
    </div>
    <div class="caption">Только завершённые интервалы по {frame.grid.interval_s / 60} мин.</div>
    <div class="caption">Текущий с {elapsed(frame.grid.current_start_s)} · {totals(buckets.current)}</div>
  </div>
  <dl>
    <dt>Способ</dt><dd>{method(check)}</dd>
    <dt>Ожидался протокол</dt><dd>{protocol(check.expected_protocol)}</dd>
    {#if raw && 'controls' in raw}
      {#each raw.controls as control, i}
        <dt>Контроль {i + 1}</dt>
        <dd>{outcomes[control.outcome]}{control.reason ? ` · ${reason(control.reason)}` : ''}
          {control.observed_protocol ? ` · ${protocol(control.observed_protocol)}` : ''}</dd>
      {/each}
    {:else}
      <dt>Подтверждён</dt><dd>{protocol(raw?.service?.observed_protocol)}</dd>
      {#if raw?.service && raw.service.outcome !== row.latest?.assessed.outcome}
        <dt>До оценки</dt><dd>{outcomes[raw.service.outcome]}{raw.service.reason ? ` · ${reason(raw.service.reason)}` : ''}</dd>
      {/if}
    {/if}
    <dt>Ревизия потока</dt><dd>{stream.revision}</dd>
    <dt>Стратегия</dt>
    <dd><details>
      <summary>Нет данных <Info size={14}/></summary>
      В этом снимке нет привязки проверки к стратегии
    </details></dd>
  </dl>
  <div class="line actions">
    <button class="link" onclick={() => show('graph')}><ChartNoAxesColumn size={17}/>График</button>
    <button class="link" onclick={() => show('raw')}><Brackets size={17}/>Данные JSON</button>
  </div>
</section>
