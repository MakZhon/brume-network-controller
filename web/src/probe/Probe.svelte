<script lang="ts">
  import { onDestroy, tick } from 'svelte'
  import { ArrowLeft, FileUp, GitCompare, BookOpen, Search, Trash2, Radar } from '@lucide/svelte'
  import home from '../../../docs/examples/probe_replay/home.json?raw'
  import control from '../../../docs/examples/probe_replay/control.json?raw'
  import { endpoint, filter, goals, outcome, sides, stats, statuses, time, type Report, type Row, type Side } from './model'
  import Detail from './Detail.svelte'
  import Compare from './Compare.svelte'
  import QualityBlock from './QualityBlock.svelte'
  import './probe.css'

  let {token,expired,live}:{token:string;expired:()=>void;live?:Partial<Record<Side,Report>>}=$props()
  let demo=$state.raw<Partial<Record<Side,Report>>>({})
  const reports=$derived(live??demo)
  let from=$state(0), paired=$state(false)
  let pair=$state({A:'',B:''})
  let labels=$state({A:'',B:''})
  let side=$state<Side>('A')
  let view=$state('Потоки')
  let picked=$state<string[]>([])
  let query=$state(''), transport=$state(''), result=$state('')
  let selected=$state.raw<{side:Side;row:Row}>()
  let returnTo:HTMLButtonElement|undefined
  let back=$state<HTMLButtonElement>()
  let file=$state<HTMLInputElement>()
  let examples=$state(false)
  let errors=$state({A:'',B:''})
  let loading=$state({A:false,B:false})
  const requests:Partial<Record<Side,AbortController>>={}
  const comparing=$derived(view==='Сравнение')
  const matching=$derived(comparing&&paired)
  const shown=$derived(comparing?sides:[side])
  // An empty selection means “all”. Never infer it from the current view.
  const loadedClients=$derived(new Set(sides.flatMap(s=>reports[s]?.rows.map(r=>r.flow.client)??[])))
  const clients=$derived([...new Set([...loadedClients,...picked])])
  const missing=$derived(picked.filter(ip=>!loadedClients.has(ip)))
  const visible=$derived.by(()=>{
    const rows=(s:Side)=>filter(reports[s]?.rows??[],matching?[pair[s]]:picked,query,transport,view==='Потоки'?result:'').filter(r=>!from||r.flow.events[0].ms>=from)
    return {A:rows('A'),B:rows('B')}
  })
  const rows=$derived(visible[side])
  const detail=$derived(selected&&shown.includes(selected.side)&&visible[selected.side].includes(selected.row)?selected:undefined)
  const addresses=$derived.by(()=>{
    const map=new Map<string,Row[]>()
    for(const row of rows) {
      const ip=row.flow.remote
      if(!map.has(ip))map.set(ip,[])
      map.get(ip)!.push(row)
    }
    return [...map]
  })
  function resetFilters(){
    picked=[];query=transport=result='';selected=undefined;from=0;paired=false;pair={A:'',B:''}
  }
  function cancel(s:Side){
    requests[s]?.abort()
    delete requests[s]
    loading[s]=false
  }
  onDestroy(()=>sides.forEach(cancel))
  function clear(){
    for(const s of sides){cancel(s);labels[s]=errors[s]=''}
    demo={};examples=false;side='A';view='Потоки';resetFilters()
  }
  async function load(s:Side,source:File|string,label:string){
    examples=false
    cancel(s)
    errors[s]=''
    if(typeof source!=='string'&&source.size>524288){
      errors[s]='Размер журнала превышает 512 КиБ.'
      return
    }
    const request=new AbortController()
    requests[s]=request
    loading[s]=true
    try {
      // Send the original bytes: parsing here could erase duplicate keys.
      const body=typeof source==='string'?source:await source.arrayBuffer()
      if(request.signal.aborted)return
      if(location.hostname!=='127.0.0.1')throw new Error()
      const response=await fetch('/api/v1/management/probe/replay',{
        method:'POST',mode:'same-origin',credentials:'omit',cache:'no-store',redirect:'error',
        headers:{Authorization:`Bearer ${token}`,'Content-Type':'application/json'},
        body,signal:AbortSignal.any([request.signal,AbortSignal.timeout(9000)]),
      })
      if(request.signal.aborted)return
      if(response.status===401||response.status===403){expired();return}
      const data=await response.json()
      if(request.signal.aborted)return
      if(!response.ok){errors[s]=data.message||'Запрос отклонён.';return}
      if(data.dataset!=='demo'||data.tested!==false||!Array.isArray(data.rows))throw new Error()
      demo={...reports,[s]:data}
      labels[s]=label
      if(selected?.side===s)selected=undefined
    }catch{
      if(!request.signal.aborted)errors[s]='Не удалось прочитать сеанс. Проверьте файл и связь с локальным API.'
    }finally{
      if(requests[s]===request)cancel(s)
    }
  }
  function change(next:string,s=side){
    side=s;view=next;examples=false;selected=undefined
  }
  async function open(s:Side,row:Row,button:HTMLButtonElement){
    returnTo=button;selected={side:s,row}
    await tick()
    back?.focus({preventScroll:true})
    const reader=back?.closest('.reader')
    reader?.scrollTo(0,0)
    reader?.scrollIntoView({block:'nearest'})
  }
  async function close(){
    selected=undefined
    await tick()
    returnTo?.focus()
  }
</script>

{#snippet attempt(r:Row)}
  {@const f=r.flow}
  <button class="flow-line" data-flow={f.id} aria-pressed={detail?.row===r} onclick={e=>open(side,r,e.currentTarget)}>
    <span class="between wrap"><b>{f.goal==='dns'?'Вопрос: ':''}{f.domain??'Имя неизвестно'}</b><span class="verdict {outcome(r)}">{statuses[r.result.status]}</span></span>
    <span>{f.client} → {f.goal==='dns'?'резолвер ':''}{endpoint(f.remote,f.remote_port)}</span>
    <small>№{f.id} · {f.transport.toUpperCase()} · {goals[f.goal]}</small>
    {#if live}<small>{r.name_source?.toUpperCase()??'Без имени'} · {time(f.events[0].ms)} — {time(r.last_ms??null)} · ↑ {r.packets_out} пак. / {r.bytes_out} Б · ↓ {r.packets_in} пак. / {r.bytes_in} Б</small>{/if}
  </button>
{/snippet}

<div class="lib content probe" class:reading={!!detail}>
  <div class="probe-controls stack">
    {#if !live}<div class="between wrap">
      <h1>Зондирование</h1>
      <div class="row wrap">
        <button class="soft" aria-expanded={examples} onclick={()=>examples=!examples}><BookOpen/>Открыть пример</button>
        <button class="primary" onclick={()=>file?.click()}><FileUp/>Импортировать сеанс</button>
        <input hidden type="file" accept=".json,application/json" bind:this={file} onchange={()=>{
          if(!file)return
          const source=file.files?.[0]
          if(source)void load(side,source,'Из файла')
          file.value=''
        }}/>
        <button aria-label="Очистить" title="Очистить оба сеанса" onclick={clear}><Trash2/></button>
      </div>
    </div>{/if}
    <div class="sessions">
      {#each sides as s}
        {@const report=reports[s]}
        <button data-side={s} aria-pressed={side===s} onclick={()=>change(view,s)}>
          <span class="letter">{s}</span>
          <span><b>{live?(report?'Запись '+s:'Нет записи'):labels[s]||'Выберите сеанс'}</b>
            <small>{#if report}Окно {time(report.window_ms)} · Ожидание {time(report.wait_ms)}{:else if !live}Пример или входной JSON до 512 КиБ{/if}</small>
          </span>
        </button>
      {/each}
      <button class="compare-action" onclick={()=>change('Сравнение',!reports.A?'A':!reports.B?'B':side)}><GitCompare/>Сравнить</button>
    </div>
    {#if examples}
      <div class="row wrap" data-examples>
        <strong>Пример для {side}</strong>
        <button onclick={()=>load(side,home,'Главная')}>Главная</button>
        <button onclick={()=>load(side,control,'Контроль')}>Контроль</button>
      </div>
    {/if}
    {#each sides as s}
      {#if loading[s]}<div class="row">Разбор {s}… <button class="small" onclick={()=>cancel(s)}>Отменить</button></div>{/if}
      {#if errors[s]}<div class="probe-warning" role="alert"><b>Сеанс {s} не загружен.</b> {errors[s]} {reports[s]?'Предыдущие данные сохранены.':''}</div>{/if}
    {/each}
    {#if !reports.A&&!reports.B}
      {#if !live}<div class="probe-box blank">
        <Radar/><h2>Разбор сеанса</h2>
        <p>Выберите A или B. Откройте пример или импортируйте учебный журнал.</p>
        <p>Данные остаются в памяти вкладки до очистки, выхода или перезагрузки.</p>
        <button class="primary space" onclick={()=>load(side,home,'Главная')}>Открыть «Главная» в {side}</button>
      </div>{/if}
    {:else}
      <div class="between wrap">
        <div class="row wrap views">
          {#each ['Потоки','Адреса','Сравнение'] as tab}
            <button class:soft={view===tab} aria-pressed={view===tab} onclick={()=>change(tab)}>{tab}</button>
          {/each}
        </div>
        <button class="link" onclick={resetFilters}>Сбросить фильтры</button>
      </div>
      {#if live&&comparing}
        <div class="row wrap">
          <button aria-pressed={!paired} class:soft={!paired} onclick={()=>{paired=false;selected=undefined}}>Строгое сравнение</button>
          <button aria-pressed={paired} class:soft={paired} onclick={()=>{paired=true;selected=undefined}}>Разные клиенты</button>
          {#if paired}
            {#each sides as s}
              <select class="auto" aria-label="Клиент {s}" bind:value={pair[s]} onchange={()=>selected=undefined}>
                <option value="">Клиент {s}</option>
                {#each reports[s]?.clients??[] as ip}<option>{ip}</option>{/each}
              </select>
            {/each}
          {/if}
        </div>
      {/if}
      {#if !matching}<div class="row wrap clients">
        <b>Клиенты</b>
        <button class="small" class:soft={!picked.length} aria-pressed={!picked.length} onclick={()=>{picked=[];selected=undefined}}>Все</button>
        {#each clients as ip}
          <button class="small" class:soft={picked.includes(ip)} aria-pressed={picked.includes(ip)}
            onclick={()=>{picked=picked.includes(ip)?picked.filter(x=>x!==ip):[...picked,ip];selected=undefined}}>{ip}</button>
        {/each}
      </div>
      {/if}
      {#if matching&&sides.some(s=>pair[s]&&!reports[s]?.clients?.includes(pair[s]))}
        <div class="probe-warning">Адрес в паре больше не доступен. Выберите клиентов заново.</div>
      {/if}
      {#if missing.length&&!matching}
        <div class="probe-warning" role="status">
          В загруженных сеансах больше нет выбранных IP: {missing.join(', ')}.
          Фильтр сохранён. Снимите выбор этих адресов или нажмите «Все».
        </div>
      {/if}
      <div class="row wrap selectors">
        {#if live}<label>Начало с (мс)<input type="number" min="0" max="120000" bind:value={from}/></label>{/if}
        <label class="search grow"><Search/><input type="search" aria-label="Имя или IP" placeholder="Имя или IP" bind:value={query} oninput={()=>selected=undefined}/></label>
        <select class="auto" aria-label="Транспорт" bind:value={transport} onchange={()=>selected=undefined}>
          <option value="">Все транспорты</option><option value="tcp">TCP</option><option value="udp">UDP</option>
        </select>
        {#if view==='Потоки'}
          <select class="auto" aria-label="Результат" bind:value={result} onchange={()=>selected=undefined}>
            <option value="">Все результаты</option><option value="observed">Цель достигнута</option><option value="failed">Сбои</option><option value="unknown">Без оценки</option>
          </select>
        {/if}
      </div>
      {#each shown as s}
        {@const data=reports[s]}
        {@const count=stats(visible[s])}
        {#if data}
          {#if data.quality}<QualityBlock q={data.quality} label={s}/>{/if}
          <div class="probe-stats" data-summary={s}>
            <strong>{s} · Показано {count.flows} из {data.rows.length}</strong>
            <span>Удалённых IP <b>{count.ips}</b></span>
            <span class="observed">Достигнуто <b>{count.observed}</b></span>
            <span class="failed">Сбоев <b>{count.failed}</b></span>
            <span class="unknown">Без оценки <b>{count.unknown}</b></span>
          </div>
          {#if !data.rows.length}<p>Сеанс {s} пуст. Нет наблюдений.</p>
          {:else if !count.flows}<p>Сеанс {s}: нет совпадений по фильтрам.</p>{/if}
        {:else}
          <p>{live?`Нет записи ${s}`:`Выберите ${s} и откройте пример или импортируйте сеанс.`}</p>
        {/if}
      {/each}
      {#if comparing&&reports.A&&reports.B}
        {#if reports.A.window_ms!==reports.B.window_ms||reports.A.wait_ms!==reports.B.wait_ms}
          <div class="probe-warning">Различаются окна или пороги ожидания. Учитывайте это при сравнении.</div>
        {/if}
        {#if live&&reports.A.quality?.verified_visibility!==reports.B.quality?.verified_visibility}<div class="probe-warning">Видимость различается.</div>{/if}
        {#if paired}<small>Выберите оба IP. Группы по имени, его источнику, транспорту, порту и цели. Без имени нужен одинаковый адрес. Отсутствие пары не означает сбой.</small>
        {:else}<small>Сопоставлены попытки с одинаковыми клиентом, узлом, портом назначения, транспортом, целью и именем. Загрузка страницы не проверена.</small>{/if}
      {/if}
    {/if}
  </div>
  <div class="probe-grid" class:single={comparing&&!detail}>
    <div class="entries">
      {#if comparing}
        {#if reports.A&&reports.B}<Compare a={visible.A} b={visible.B} {open} {paired}/>{/if}
      {:else if view==='Потоки'}
        {#each rows as row}{@render attempt(row)}{/each}
      {:else}
        {#each addresses as [ip,attempts] (ip)}
          <details>
            <summary>{ip} · Попыток: {attempts.length}</summary>
            {#if live}<p>Первое появление: {time(Math.min(...attempts.map(r=>r.flow.events[0].ms)))} · Последнее: {time(Math.max(...attempts.map(r=>r.last_ms??0)))}</p>{/if}
            {#if attempts.some(r=>r.flow.goal==='dns')}<div>Для DNS это IP резолвера. Адрес ресурса из ответа неизвестен.</div>{/if}
            {#each attempts as row}{@render attempt(row)}{/each}
          </details>
        {/each}
      {/if}
    </div>
    {#if detail}
      <div class="reader probe-box">
        <button class="link" bind:this={back} onclick={close}><ArrowLeft/>Назад к списку</button>
        {#key detail.row}<Detail row={detail.row} side={detail.side}/>{/key}
      </div>
    {:else if !comparing&&rows.length}
      <div class="probe-box blank prompt"><Radar/><h2>Выберите попытку</h2><p>Здесь появятся этапы обмена, время ответа и журнал событий.</p></div>
    {/if}
  </div>
</div>
