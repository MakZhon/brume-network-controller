<script lang="ts">
  import type {Quality} from './model'
  let {q,label}:{q:Quality;label:string}=$props()
</script>
<div class="probe-stats">
  <strong>Качество наблюдения · {label}</strong>
  <span>↑ {q.packets_out} пак. · {q.bytes_out} Б</span>
  <span>↓ {q.packets_in} пак. · {q.bytes_in} Б</span>
  <span>Узлов: {q.nodes}</span>
  <span class:failed={q.dropped!==0}>Потери ядра: {q.dropped??'неизвестны'}</span>
  <span>Не прочитано: {q.unread} · Пропущено по лимиту: {q.skipped}</span>
  <span>Усечено: {q.truncated} · Не разобрано: {q.unsupported}</span>
  {#if q.unrelated}<small>Посторонние события: {q.unrelated}. На результаты других потоков не влияют.</small>{/if}
  {#if q.localized}<small>Неопределённость ограничена затронутыми потоками: {q.localized} пак.</small>{/if}
  {#if q.omitted_events}<small>Лента сокращена: опущено {q.omitted_events} событий. Диагностика продолжалась.</small>{/if}
  {#if !q.verified_visibility}<small>Видимость не подтверждена. Ускорение пересылки может скрывать пакеты даже без потерь.</small>{/if}
  {#if q.dropped!==0||q.unread||q.skipped||q.unlocated}
    <strong class="unknown">Наблюдение неполное. Учитывайте пропуски до сравнения.</strong>
  {/if}
</div>
