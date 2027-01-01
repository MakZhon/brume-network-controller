<script lang="ts">
  import { compare, endpoint, explanation, goals, outcome, sides, stats, statuses, time, type Row, type Side } from './model'
  let {a,b,open,paired=false}:{a:Row[];b:Row[];paired?:boolean;open:(side:Side,row:Row,button:HTMLButtonElement)=>void}=$props()
  const groups=$derived(compare(a,b,paired))
</script>

<div class="comparison stack">
  <strong>Групп: {groups.length} · Общих: {groups.filter(g=>g.A.length&&g.B.length).length}</strong>
  {#each groups as group}
    {@const f=group.flow}
    <section class="probe-box group">
      <div class="between wrap">
        <h3>{f.domain??'Имя неизвестно'} · {goals[f.goal]}</h3>
        {#if !group.A.length||!group.B.length}<span class="tag lilac">Только {group.A.length?'A':'B'}</span>{/if}
      </div>
      {#if paired}
        <p>{f.transport.toUpperCase()} · {f.remote_port} · {f.domain?(f.goal==='dns'?'Вопрос DNS':'SNI'):'Без имени'}</p>
        {#if group.A.length&&group.B.length}
          {#if !f.domain}<small>Совпадает адрес. Общий сервис не подтверждён.</small>
          {:else if new Set([...group.A,...group.B].map(r=>r.flow.remote)).size>1}
            <strong>Адреса серверов различаются</strong>
          {/if}
        {/if}
      {:else}
        <p>{f.client} → {f.goal==='dns'?'резолвер ':''}{endpoint(f.remote,f.remote_port)} · {f.transport.toUpperCase()}</p>
      {/if}
      {#if f.goal==='dns'}<small>Указано имя вопроса. IP ресурса из ответа неизвестен.</small>{/if}
      {#if new Set([...group.A,...group.B].map(r=>r.flow.complete)).size>1}
        <p>Полнота наблюдений различается.</p>
      {/if}
      {#if new Set([...group.A,...group.B].map(r=>r.flow.existing)).size>1}
        <p>Часть потоков существовала до начала сеанса.</p>
      {/if}
      <div class="pair">
        {#each sides as side}
          {@const rows=group[side]}
          {@const totals=stats(rows)}
          <div>
            <strong>Сеанс {side}</strong>
            {#if !rows.length}<p>Нет попыток в выборке</p>
            {:else if group.A.length>1||group.B.length>1}
              <small>По итогам: достигнуто {totals.observed} · сбоев {totals.failed} · без оценки {totals.unknown}</small>
            {/if}
            {#each rows as row}
              <button class="attempt" data-attempt="{side}-{row.flow.id}" onclick={e=>open(side,row,e.currentTarget)}>
                {#if paired}<b>{row.flow.client} → {row.flow.remote}</b>{/if}
                {#if row.flow.goal==='tls'&&row.flow.events.some(e=>e.kind==='client_hello')}<small>ClientHello отправлен</small>{/if}
                <span class="between wrap"><span class="verdict {outcome(row)}">{statuses[row.result.status]}</span><b>Журнал №{row.flow.id} →</b></span>
                <span>{explanation(row)}</span>
                {#if row.omitted}<small>Лента сокращена: опущено {row.omitted} событий.</small>{/if}
                {#if row.result.goal_seen}<strong>Цель достигнута за {time(row.result.elapsed_ms)}</strong>{/if}
                <small>Встречное событие: {time(row.first_reverse_ms)} · Данные: {time(row.first_inbound_payload_ms)}</small>
                <small>{row.flow.complete?(row.last_ms===undefined?'Полное наблюдение':'Нет известных пропусков'):'Неполное наблюдение'} · {row.flow.existing?'Поток существовал':'Видно начало'}</small>
              </button>
            {/each}
          </div>
        {/each}
      </div>
    </section>
  {/each}
</div>
