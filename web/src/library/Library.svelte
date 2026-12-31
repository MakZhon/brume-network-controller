<script lang="ts">
  import {onMount,tick,untrack} from 'svelte'
  import {Plus,Search,ChevronRight,Pencil,Trash2,Waypoints,History,X,ArrowLeft,Layers} from '@lucide/svelte'
  import {bindings,ambiguousNames,displayStrategyId,choices,contextFor,contextName,draftOf,events,key,makeStep,pair,reason,
    type State,type Methods,type Summary,type Detail,type Pair,type Draft,type Method,type Binding,type Assignment,type Usage} from './model.ts'
  import {client,pages,queue,Problem,message} from './client.ts'
  import Modal from './Modal.svelte'
  import Tile from './Tile.svelte'
  import Preview from './Preview.svelte'
  import Catalog from './Methods.svelte'
  import Builder from './Builder.svelte'

  let {token,page=$bindable(),active,expired}:{token:string;page:number;active:boolean;expired:()=>void}=$props()
  const api=untrack(()=>client(token,expired))
  const run=queue(3)
  let catalog=$state.raw<Methods>(), snapshot=$state.raw<State>()
  let items=$state.raw<Summary[]>([])
  let details=$state<Record<string,Detail>>({})
  let failures=$state<Record<string,string>>({})
  const rules=$derived(snapshot?bindings(snapshot):[])
  const method=(id:string)=>catalog!.methods.find(m=>m.id===id)!
  let selected=$state<Pair>()
  let stepIndex=$state(0), mobileCard=$state(false), scroll=0
  let search=$state(''), filter=$state('Все')
  const progress=$derived(items.filter(i=>details[key(i)]||failures[key(i)]).length)
  const rows=$derived(items.filter(i=>{
    if(filter!=='Все'&&(filter==='Мои')!==(i.source==='user'))return false
    const q=search.toLowerCase().trim()
    return i.name.toLowerCase().includes(q)||details[key(i)]?.strategy.steps.some(s=>
      `${s.method} ${method(s.method)?.name}`.toLowerCase().includes(q))
  }))
  const current=$derived(selected&&details[key(selected)]?.strategy)
  const latest=$derived(items.find(i=>i.strategy_id===selected?.strategy_id))
  const used=$derived(rules.filter(r=>r.assignment?.strategy_id===selected?.strategy_id))
  const editable=$derived(latest?.source==='user'&&latest.revision===selected?.revision)
  let loading=$state(false),busy=$state(false),stale=$state(false)
  let error=$state(''),notice=$state(''),loadError=$state(''),uncertain=$state(false)
  let draft=$state<Draft>(),base=$state<Pair>(),startPicker=$state(false),originId=$state('')
  const origin=$derived(rules.find(r=>r.id===originId))
  // Keep the open card's rule until a new draft is actually saved.
  let draftOriginId=$state('')
  const draftOrigin=$derived(rules.find(r=>r.id===draftOriginId))
  let dialog=$state<'new'|'rule'|'assign'|'confirm'|'unassign'|'delete'|'leave'|'history'|''>('')
  let newDraft=$state<Draft>(), rule=$state<Binding>(), candidate=$state<Pair>()
  let accepted=$state(false), assessment=$state<Assignment>(),generation=0
  const duplicates=$derived(ambiguousNames([
    ...items,...rules.map(r=>r.assignment),assessment,
    current&&{strategy_id:current.id,name:current.name}
  ]))
  let history=$state<Summary[]>([]), blockers=$state<Usage[]>([])
  let next=()=>{},epoch=0,action=0,alive=true
  const pendingReads=new Map<string,Promise<void>>()
  function detail(p:Pair){
    const k=key(p),version=epoch
    if(details[k])return Promise.resolve()
    if(pendingReads.has(k))return pendingReads.get(k)!
    const job=run(async()=>{
      if(!alive||version!==epoch)return
      try{
        const d=await api.request('get',pair(p))
        if(alive&&version===epoch)details[k]=d
      }catch(e){if(alive&&version===epoch)failures[k]=message(e)}
      finally{if(version===epoch)pendingReads.delete(k)}
    })
    pendingReads.set(k,job)
    return job
  }
  async function reload(wanted?:Pair){
    const version=++epoch
    pendingReads.clear()
    loading=true;loadError=''
    try{
      const [data,methods,list]=await Promise.all([
        api.request('state',undefined),catalog??api.request('methods',undefined),
        pages(offset=>api.request('list',{offset,limit:50}))
      ])
      if(!alive||version!==epoch)return
      snapshot=data;catalog=methods;items=list;details={};failures={}
      const matching=list.find(i=>i.strategy_id===wanted?.strategy_id)
      selected=matching&&wanted?pair(wanted):list[0]&&pair(list[0])
      if(!matching){stepIndex=0;originId=''}
      if(selected)void detail(selected)
      // Feed the shared queue incrementally so a card click can overtake indexing.
      let n=0
      async function index(){
        while(alive&&version===epoch&&n<list.length)await detail(list[n++])
      }
      for(let i=0;i<3;i++)void index()
    }catch(e){if(alive&&version===epoch)loadError=message(e)}
    finally{if(version===epoch)loading=false}
  }
  onMount(()=>{
    void reload()
    function warn(e:BeforeUnloadEvent){if(draft||newDraft||busy){e.preventDefault();e.returnValue=true}}
    window.addEventListener('beforeunload',warn)
    return ()=>{alive=false;epoch++;action++;api.close();window.removeEventListener('beforeunload',warn)}
  })
  function close(){
    action++;dialog='';newDraft=undefined;accepted=false;assessment=undefined;error='';blockers=[]
  }
  function dismiss(){
    if(busy)return
    if(dialog==='leave'&&newDraft){dialog='new';return}
    if(dialog==='new'&&newDraft){leave(close);return}
    close()
  }
  $effect(()=>{if(!active)untrack(()=>{
    if(newDraft)dialog='new'
    else close()
  })})
  export function leave(fn:()=>void){
    if(busy)return
    if(draft||newDraft){
      next=fn;dialog='leave'
    }else{close();notice='';fn()}
  }
  export async function refresh(){
    if(loading||busy||newDraft)return
    close();notice=''
    await reload(selected)
    if(!loadError)uncertain=false
  }
  function choose(p:Pair,fromRule=''){
    close()
    if(page===0&&!mobileCard)scroll=window.scrollY
    else if(page!==0)scroll=0
    if(page!==0||fromRule){filter='Все';search=''}
    page=0;originId=fromRule;stepIndex=0;selected=pair(p);mobileCard=true
    void detail(p)
    window.scrollTo(0,0)
  }
  function back(){
    mobileCard=false
    void tick().then(()=>{
      document.querySelector<HTMLElement>('.list .chosen.pick')?.focus({preventScroll:true})
      window.scrollTo(0,scroll)
    })
  }
  function resetDraft(){
    draft=undefined;base=undefined;draftOriginId='';stale=false;close()
  }
  function begin(data:Draft,previous?:Pair,picker=false){
    close();page=0;notice='';startPicker=picker;draft=data;base=previous;stale=false
    window.scrollTo(0,0)
  }
  function edit(copy:boolean,add=false){
    if(!current||!selected)return
    draftOriginId=originId
    const data=draftOf(current)
    if(copy)data.name+=' · копия'
    begin(data,copy?undefined:pair(selected),add)
  }
  function create(m?:Method,r?:Binding){
    close();draftOriginId=r?.id??''
    newDraft={name:m?.name??'',...contextFor(m,r),steps:m?[makeStep(m,crypto.randomUUID())]:[]}
    dialog='new'
  }
  function openRule(r:Binding){
    close();rule=r;dialog='rule'
  }
  async function assess(r:Binding,p:Pair){
    close();dialog='confirm';rule=r;candidate=pair(p);generation=snapshot!.catalog_generation
    const id=action
    try{
      const result=await api.request('assess',{...pair(p),binding_id:r.id,expected_generation:generation})
      if(id!==action)return
      if(result.catalog_generation===generation&&key(result.assignment)===key(p))assessment=result.assignment
      else error='Оценка устарела. Перечитайте библиотеку и выберите версию заново.'
    }catch(e){if(id===action)error=message(e)}
  }
  async function versions(p:Pair){
    close();dialog='history';history=[]
    const id=action
    try{
      const list=await pages(offset=>api.request('history',{strategy_id:p.strategy_id,offset,limit:50}),true)
      if(id===action)history=list
    }catch(e){if(id===action)error=message(e)}
  }
  async function write(fn:()=>Promise<(Pair & {changed:boolean})|undefined>,success:string){
    if(busy||loading||uncertain||!active)return
    busy=true;error=notice=''
    try{
      const saved=await fn()
      if(!alive)return
      if(saved)originId=draftOriginId
      const from=originId
      resetDraft()
      if(saved){filter='Все';search='';stepIndex=0;mobileCard=true}
      await reload(saved??selected)
      if(!alive)return
      if(saved){
        const assigned=rules.find(r=>r.id===from)?.assignment??used.find(r=>r.assignment?.revision!==saved.revision)?.assignment
        notice=saved.changed?`Сохранена v${saved.revision}.`:'Без изменений. Новая версия не создана.'
        if(!loadError&&assigned?.strategy_id===saved.strategy_id&&assigned.revision!==saved.revision)
          notice+=` Правило по-прежнему использует v${assigned.revision}.`
      }else notice=success
      window.scrollTo(0,0)
    }catch(e){
      if(!alive)return
      if(e instanceof Problem){
        if(e.data.code==='stale'&&draft)stale=true
        error=message(e);blockers=e.data.usage??[]
        if(dialog==='confirm'){assessment=undefined;accepted=false}
      }else{
        close();uncertain=true
        await reload(selected)
        error='Ответ на запись потерян. Операция могла завершиться. Сверьте библиотеку и историю перед новой записью.'
      }
    }finally{busy=false}
  }
  function save(strategy:Draft,previous?:Pair){
    void write(async()=>{
      const result=previous?await api.request('revise',{strategy,strategy_id:previous.strategy_id,expected_revision:previous.revision}):
        await api.request('create',{strategy})
      return result
    },'saved')
  }
  function assign(){
    if(!assessment||!candidate||!rule||assessment.status==='incompatible'||(assessment.status==='needs_review'&&!accepted))return
    const data={...candidate,binding_id:rule.id,expected_generation:generation,...(accepted?{accept_needs_review:true as const}:{})}
    void write(async()=>{await api.request('assign',data);return undefined},'Назначено локально. Остальные правила сохранены.')
  }
  function removeAssignment(r:Binding){
    const data={binding_id:r.id,expected_generation:generation}
    void write(async()=>{await api.request('unassign',data);return undefined},'Назначение снято.')
  }
  function remove(s:Summary){
    void write(async()=>{
      await api.request('delete',{strategy_id:s.strategy_id,expected_revision:s.revision})
      selected=undefined;originId='';mobileCard=false;filter='Все';search=''
      return undefined
    },'Стратегия удалена.')
  }
</script>

{#snippet status(a:Assignment|null)}
  {#if a}{a.name} · v{a.revision}{#if duplicates.has(a.name)}{' · '+displayStrategyId(a.strategy_id)}{/if}{:else}Не назначено{/if}
{/snippet}
{#snippet errors()}
  {#if error||loadError}
    <div class="warning" role="alert">{error||loadError}
      <button class="link" disabled={busy||loading} onclick={refresh}>Перечитать библиотеку</button>
    </div>
  {/if}
{/snippet}
<div class="lib content">
  {#if !dialog}{@render errors()}{/if}
  {#if uncertain}
    <div class="warning">Запись приостановлена до проверки данных.
      {#if draft&&!loading&&!loadError}
        <p>Записи с таким названием: {items.filter(i=>i.name===draft?.name).map(i=>`${i.name} · v${i.revision} (${displayStrategyId(i.strategy_id)})`).join(', ')||'нет'}.</p>
      {/if}
      <button class="link" disabled={busy||loading} onclick={refresh}>Перечитать данные</button>
    </div>
  {/if}
  {#if notice}<div class="note" role="status">{notice}</div>{/if}
  {#if draft&&catalog}
    <div class="between wrap">
      <button class="link" disabled={busy} onclick={()=>leave(resetDraft)}><X/>Закрыть редактор</button>
      {#if uncertain}<small>Проверьте список перед повторным сохранением.</small>{/if}
    </div>
    <Builder {catalog} {draft} {base} {api} busy={busy||uncertain||loading} {startPicker} {stale} origin={draftOrigin?.label} active={active&&!dialog} {save}/>
  {:else if page===3}
    <h1>Как начать</h1>
    <section class="panel pad stack space">
      <h2>От метода к правилу</h2>
      <p><b>Метод</b> — одно действие, например разделение данных. Полный набор действий и параметров открыт в «Методах».</p>
      <p><b>Шаг</b> — вызов метода с настройками. Укажите границу host+1, чтобы увидеть разделение после первой буквы имени.</p>
      <p><b>Стратегия</b> — упорядоченные шаги. Шесть встроенных вариантов — учебные примеры. Измените копию или создайте свой вариант и сохраните версию.</p>
      <p><b>Правило</b> задаёт условия и выбирает версию. Откройте «Правила» → YouTube → Видео · TCP 443. Просмотрите схему, выберите версию и отдельно подтвердите назначение.</p>
      <p>Сохранения остаются после перезапуска. Новая версия не меняет старых назначений. Испытания не проводятся. Временный редактор сервисов хранит отдельный черновик вкладки.</p>
    </section>
  {:else if loading}
    <p role="status">Читаем локальную библиотеку…</p>
  {:else if catalog&&snapshot&&!loadError}
    {#if page===0}
      <div class="between intro wrap">
        <div><h1>Стратегии</h1><p>Выберите стратегию, чтобы посмотреть её шаги или создать свой вариант.</p></div>
        <button class="primary" onclick={()=>create()}><Plus/>Создать стратегию</button>
      </div>
      <div class="library-grid" class:mobileCard>
        <section class="list">
          <div class="search"><Search/><input type="search" aria-label="Поиск по имени или методу" placeholder="Поиск по имени или методу" bind:value={search}/></div>
          <div class="filters">{#each ['Все','Мои','Встроенные'] as name}
            <button class:chosen={filter===name} onclick={()=>filter=name}>{name}</button>
          {/each}</div>
          {#if progress<items.length}<small role="status">Загрузка шагов: {progress} из {items.length}. Поиск пока неполный.</small>{/if}
          {#if Object.keys(failures).length}<p class="warning">Не все шаги загружены. Поиск неполный. <button class="link" onclick={refresh}>Повторить</button></p>{/if}
          {#each rows as item (item.strategy_id)}
            {@const s=details[key(item)]?.strategy}
            <button class="pick" class:chosen={selected?.strategy_id===item.strategy_id} data-strategy={item.strategy_id} onclick={()=>choose(item)}>
              <Tile method={s&&method(s.steps[0].method)}/><span class="grow"><strong>{item.name} · v{item.revision}</strong>
                <small>{contextName(item)} · {item.source==='user'?'Моя':'Встроенная'}</small>
                <small>Шагов: {s?.steps.length??'…'} · Назначений: {item.references}{#if item.revision>1}{' · По всем версиям: '+item.total_references}{/if}</small>
                {#if duplicates.has(item.name)}<small>ID стратегии · {displayStrategyId(item.strategy_id)}</small>{/if}
                {#if selected?.strategy_id===item.strategy_id&&selected.revision!==item.revision}
                  <small class="opened-version">Открыта v{selected.revision}</small>
                {/if}
              </span><ChevronRight/>
            </button>
          {:else}{#if progress===items.length&&!Object.keys(failures).length}<p>Нет подходящих стратегий. Измените фильтр или поиск.</p>{/if}{/each}
        </section>
        <section class="info">
          <button class="link mobile" onclick={back}><ArrowLeft/>К списку</button>
          {#if selected&&current&&latest}
            {@const p=selected}
            {@const s=current.steps[stepIndex]}
            {@const m=method(s.method)}
            {@const refs=used.filter(r=>r.assignment?.revision===p.revision)}
            {#if origin}<div class="note between wrap"><button class="link" onclick={()=>page=1}><ArrowLeft/>{origin.label}</button>
              {#if origin.assignment?.strategy_id!==p.strategy_id||origin.assignment?.revision!==p.revision}
                <button class="soft" onclick={()=>assess(origin!,p)}>Назначить этому правилу</button>
              {/if}
            </div>{/if}
            <div class="panel">
              <div class="block">
                <div class="between wrap">
                  <div class="row wrap"><span class="tag lilac">{current.transport.toUpperCase()}</span><span class="tag">{events[current.event]}</span>
                    <span class="tag">{latest.source==='user'?'Моя':'Встроенная'} · v{p.revision}</span></div>
                  <div class="row wrap">
                    {#if latest.source==='user'}<button class="icon" aria-label="Удалить стратегию" onclick={()=>dialog='delete'}><Trash2/></button>{/if}
                    <button class="small" onclick={()=>edit(!editable)}><Pencil/>{editable?'Изменить':'Изменить копию'}</button>
                  </div>
                </div>
                <h2 class="space">{current.name} · v{p.revision}</h2>
                {#if duplicates.has(current.name)}<small>ID стратегии · {displayStrategyId(current.id)}</small>{/if}
                {#if current.description}<p>{current.description}</p>{/if}
                {#if latest.revision!==p.revision}<button class="link" onclick={()=>choose(latest!,originId)}>Открыть последнюю v{latest.revision}</button>{/if}
                <Preview method={m} step={s} context={current} steps={current.steps}/>
                <small class="space">Структура проверена · Испытания: Не проверялась · Наличие зависимостей неизвестно</small>
              </div>
              <div class="block divide">
                <div class="between wrap"><h3>Шаги стратегии · {current.steps.length}</h3>
                  <button class="link" disabled={current.steps.length>=32} onclick={()=>edit(!editable,true)}><Plus/>Добавить шаг</button></div>
                {#each current.steps as st,i}
                  <button class="step" class:selected={stepIndex===i} onclick={()=>stepIndex=i}>
                    <span class="num">{i+1}</span><span class="grow"><strong>{method(st.method).name}</strong><small>{st.method}</small></span><ChevronRight/>
                  </button>
                {/each}
                {#each details[key(p)].resources as resource}
                  <p>{resource.name} · {resource.producer?`Результат шага ${current.steps.findIndex(x=>x.id===resource.producer?.step_id)+1}`:'Внешняя ссылка · наличие неизвестно'}
                    → {resource.consumers.map(c=>'шаг '+(current!.steps.findIndex(x=>x.id===c.step_id)+1)).join(', ')||'нет потребителей'}</p>
                {/each}
                <details class="space"><summary>Параметры шага · {s.method}</summary><div><pre>{JSON.stringify(s,null,2)}</pre></div></details>
                <button class="link space" onclick={()=>versions(p)}><History/>История версий · {latest.revision}</button>
              </div>
              <div class="block divide">
                <div class="between wrap"><h3>Где используется · v{p.revision}: {refs.length}</h3>
                  <button class="soft small" onclick={()=>dialog='assign'}><Waypoints/>Назначить</button></div>
                <small>Все версии: {used.length} назначений</small>
                {#each used as r}
                  <button class="step" onclick={()=>openRule(r)}><span class="grow">{r.label}{r.enabled?'':' · Выключено'}</span><span class="tag">v{r.assignment?.revision}</span><ChevronRight/></button>
                {:else}<p>Можно назначить совместимому правилу.</p>{/each}
              </div>
            </div>
          {:else if selected}<p>{failures[key(selected)]??'Загрузка версии…'}</p>{/if}
        </section>
      </div>
    {:else if page===1}
      <div class="intro"><h1>Правила</h1><p>Выберите стратегию отдельно для каждого компонента сервиса. Правил: {rules.length}.</p></div>
      {#each snapshot.catalog.services as service}
        <section class="panel space"><div class="block"><h2>{service.name}</h2></div>
          {#each rules.filter(r=>r.service_id===service.id) as r}
            <div class="row wrap block divide" data-rule={r.id}>
              <Tile method={r.assignment&&details[key(r.assignment)]?method(details[key(r.assignment)].strategy.steps[0].method):undefined}/>
              <div class="grow rule-name"><b>{r.label.slice(service.name.length+3)}</b>
                <small>{r.enabled?'Включено':'Выключено'} · {r.condition}</small></div>
              {#if r.assignment}
                <button class="link" onclick={()=>choose(r.assignment!,r.id)}><Layers/>{@render status(r.assignment)}</button>
              {:else}<span class="tag">Не назначено</span>{/if}
              <button class="small" onclick={()=>openRule(r)}>Сменить</button>
            </div>
          {/each}
        </section>
      {/each}
      <p class="space">Создание и удаление правил в «Редакторе сервисов» меняет только временный каталог вкладки.</p>
    {:else if page===2}
      <div class="intro"><h1>Методы</h1><p>Действий в каталоге zapret2: {catalog.methods.length}. Откройте карточку, чтобы изучить параметры.</p></div>
      <Catalog {catalog} {active} choose={m=>create(m)}/>
    {/if}
  {/if}

  {#if active&&dialog}
    {@const titles={new:'Новая стратегия',rule:rule?.label??'Правило',assign:'Назначить стратегию',confirm:'Изменить одно правило?',unassign:'Снять назначение?',delete:'Удалить стратегию?',history:'История версий',leave:'Закрыть редактор?'}}
    <Modal title={titles[dialog]} close={dismiss}>
      {@render errors()}
      {#if dialog==='leave'}
        <p>Несохранённые изменения стратегии будут потеряны.</p>
        <div class="row wrap"><button onclick={()=>dialog=newDraft?'new':''}>Остаться</button>
          <button class="danger" onclick={()=>{resetDraft();next()}}>Закрыть без сохранения</button></div>
      {:else if dialog==='new'&&newDraft}
        {@const d=newDraft}
        {#if draftOrigin}<div class="note">{draftOrigin.label} · Назначение подтвердите отдельно.</div>{/if}
        <label>Название<input placeholder="Мой вариант" bind:value={d.name}/></label>
        <label>Описание<textarea placeholder="Необязательно" value={d.description??''} oninput={e=>d.description=e.currentTarget.value||undefined}></textarea></label>
        <label>Какие данные обрабатываем<select value={`${d.transport}:${d.event}`} onchange={e=>{
          const [transport,event]=e.currentTarget.value.split(':')
          d.transport=transport as Draft['transport'];d.event=event as Draft['event']
        }}>
          {#each Object.entries(choices) as [t,opts]}
            {#each opts as ev}<option value={`${t}:${ev}`}>{t.toUpperCase()} · {events[ev]} · {ev}</option>{/each}
          {/each}
        </select></label>
        <small>Контекст определяет доступные методы. Домен и порт задаются в правиле.</small>
        <button class="primary" onclick={()=>begin(d,undefined,!d.steps.length)}>{d.steps.length?'Открыть конструктор':'Выбрать первый метод'}</button>
      {:else if dialog==='history'}
        {#each history as h}
          <button class="step" onclick={()=>choose(h,originId)}><span class="grow">{h.name} · v{h.revision}
            <small>{new Date(h.created_at*1000).toLocaleString('ru-RU')} · Назначений: {h.references}</small></span><ChevronRight/></button>
        {:else}{#if !error}<p>Загружаем версии…</p>{/if}{/each}
      {:else if dialog==='rule'&&rule}
        {@const r=rule}
        <p>{r.enabled?'Включено':'Выключено'} · {r.condition}</p>
        <b>{@render status(r.assignment)}</b>
        {#if r.assignment}
          <small>Назначено локально · {reason[r.assignment.reason]} Испытания: Не проверялась</small>
          <div class="row wrap">
            <button class="link" onclick={()=>choose(r.assignment!,r.id)}>Открыть стратегию</button>
            <button onclick={()=>{generation=snapshot!.catalog_generation;dialog='unassign'}}>Снять назначение</button>
          </div>
        {/if}
        <button class="soft" onclick={()=>create(undefined,r)}><Plus/>Создать для правила</button>
        <h3>Выберите версию для проверки</h3>
        {#each items as item}
          <button class="step" onclick={()=>assess(r,item)}><span class="grow">{item.name} · v{item.revision}
            <small>{contextName(item)}{#if duplicates.has(item.name)}{' · '+displayStrategyId(item.strategy_id)}{/if}</small></span><ChevronRight/></button>
        {/each}
        <small>Другие версии доступны в истории стратегии.</small>
      {:else if dialog==='assign'&&selected}
        <h3>{current?.name} · v{selected.revision}</h3>
        {#if current&&duplicates.has(current.name)}<small>ID стратегии · {displayStrategyId(selected.strategy_id)}</small>{/if}
        {#each rules as r}
          <button class="step" onclick={()=>assess(r,selected!)}><span class="grow">{r.label}{r.enabled?'':' · Выключено'}
            <small>Сейчас · {@render status(r.assignment)}</small></span><ChevronRight/></button>
        {/each}
      {:else if dialog==='confirm'||dialog==='unassign'}
        <h3>{rule?.label}</h3>
        <div class="diagram"><small>Сейчас</small><b>{@render status(rule?.assignment??null)}</b>
          <small class="space">После изменения</small>
          <b>{#if dialog==='unassign'}Не назначено{:else if assessment}{@render status(assessment)}{:else if !error}Проверяем совместимость…{/if}</b>
        </div>
        {#if assessment}
          <p class:warning={assessment.status!=='compatible'}>{assessment.status==='incompatible'?'Несовместимо':assessment.status==='compatible'?'Совместимо':'Требует проверки'} · {reason[assessment.reason]}</p>
          <small>Структура проверена · Испытания: Не проверялась</small>
          {#if assessment.status==='needs_review'}<label class="row"><input type="checkbox" bind:checked={accepted}/>Понимаю предупреждение и подтверждаю выбор этой версии</label>{/if}
        {/if}
        <p>Изменится только это правило. Трафик Brume не меняется.</p>
        <div class="row wrap">
          <button disabled={busy} onclick={close}>Отмена</button>
          {#if dialog==='unassign'}<button class="primary" disabled={busy||!!error} onclick={()=>removeAssignment(rule!)}>Снять назначение</button>
          {:else}<button class="primary" disabled={busy||!assessment||assessment.status==='incompatible'||assessment.status==='needs_review'&&!accepted} onclick={assign}>Назначить</button>{/if}
        </div>
      {:else if dialog==='delete'&&latest}
        <b>{latest.name} · Все версии: {latest.revision}</b>
        {#if duplicates.has(latest.name)}<small>ID стратегии · {displayStrategyId(latest.strategy_id)}</small>{/if}
        {#if used.length||blockers.length}
          <p>Сначала снимите назначения:</p>
          {#each blockers.length?blockers:used.map(r=>({binding_id:r.id,revision:r.assignment!.revision,enabled:r.enabled})) as ref}
            <p>{rules.find(r=>r.id===ref.binding_id)?.label??ref.binding_id} · v{ref.revision}{ref.enabled?'':' · Выключено'}</p>
          {/each}
        {:else}
          <p>Вся история будет удалена без возможности отмены.</p>
          <button class="danger" disabled={busy||!!error} onclick={()=>remove(latest!)}>Удалить все версии</button>
        {/if}
      {/if}
    </Modal>
  {/if}
</div>
