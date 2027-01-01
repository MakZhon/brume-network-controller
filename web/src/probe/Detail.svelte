<script lang="ts">
  import { ArrowLeft, ArrowRight } from '@lucide/svelte'
  import { endpoint, explanation, goals, outgoing, outcome, statuses, steps, time, type Row } from './model'
  let {row,side}:{row:Row;side:string}=$props()
  const f=$derived(row.flow), r=$derived(row.result)
  let expanded=$state(false)
</script>

<section class="probe-detail" aria-label="Карточка попытки">
  <div class="between wrap">
    <span class="kicker">Сеанс {side} · №{f.id} · {goals[f.goal]}</span>
    <span class="verdict {outcome(row)}">{statuses[r.status]}</span>
  </div>
  <h2>{f.domain??'Имя неизвестно'}</h2>
  {#if row.name_source==='sni'}<small>Видимое имя SNI</small>{/if}
  {#if row.qtype!=null}<small>Тип вопроса DNS: {row.qtype}</small>{/if}
  {#if row.omitted}<p>Лента сокращена: опущено {row.omitted} событий. Основные этапы сохранены. Последний пакет: {time(row.last_ms??null)}.</p>{/if}
  <div class="endpoints">
    <div><small>Клиент</small>{endpoint(f.client,f.client_port)}</div>
    <span class="tag lilac">{f.transport.toUpperCase()}</span>
    <div><small>{f.goal==='dns'?'Резолвер':'Удалённый узел'}</small>{endpoint(f.remote,f.remote_port)}</div>
  </div>
  {#if f.goal==='dns'}
    <p>Имя вопроса: {f.domain??'неизвестно'}. IP ресурса из ответа в схеме 1 неизвестен.</p>
  {/if}
  <small>{f.existing?'Поток уже существовал':'Новый поток'} · {f.complete?(row.last_ms===undefined?'Полное наблюдение':'Нет известных пропусков'):'Неполное наблюдение'}</small>
  <div class="diagnosis {outcome(row)}">
    <strong>{explanation(row)}</strong>
    {#if r.goal_seen&&r.status!=='observed'}<div>Цель достигнута до ошибки за {time(r.elapsed_ms)}.</div>{/if}
    <p>Последний этап: {r.last?steps[r.last]:'не определён'}{r.expected?` · Ожидалось: ${steps[r.expected]}`:''}</p>
  </div>
  <div class="traffic">
    <span><ArrowRight/> Отправлено <b>{row.packets_out} пак. · {row.bytes_out} Б</b></span>
    <span><ArrowLeft/> Получено <b>{row.packets_in} пак. · {row.bytes_in} Б</b></span>
  </div>
  <div class="timings">
    <div><small>Встречное событие</small><b>{time(row.first_reverse_ms)}</b></div>
    <div><small>Входящие данные</small><b>{time(row.first_inbound_payload_ms)}</b></div>
    {#if r.status==='dns_error'&&!r.goal_seen}
      <div><small>До ошибки DNS</small><b>{time(r.elapsed_ms)}</b></div>
    {:else}
      <div><small>До цели</small><b>{time(r.goal_seen?r.elapsed_ms:null)}</b></div>
    {/if}
  </div>
  <small>Время до первого встречного события включает ACK. Прочерк — нет значения.</small>
  <h3>Журнал событий · {f.events.length}</h3>
  <ol>
    {#each f.events.slice(0,expanded?undefined:8) as e}
      {@const out=outgoing.has(e.kind)}
      <li><span>{time(e.ms)}</span>
        <span class:incoming={!out} class="direction">
          {#if out}<ArrowRight/> Исх.{:else}<ArrowLeft/> Вх.{/if}
        </span>
        <strong>{steps[e.kind]}</strong><span>{e.bytes} Б</span>
      </li>
    {/each}
  </ol>
  {#if f.events.length>8}
    <button class="link" aria-expanded={expanded} onclick={()=>expanded=!expanded}>{expanded?'Свернуть':`Все события (${f.events.length})`}</button>
  {/if}
  {#if r.expected}<div class="expected">Ожидалось · {steps[r.expected]}</div>{/if}
  <p>Загрузка страницы и работа приложения не проверены.</p>
</section>
