<script lang="ts">
  import {onMount} from 'svelte'
  import {Plus, RotateCcw, Undo2, GitCompare, CheckCircle2, ChevronRight, ArrowUp, ArrowDown, Layers, List, Boxes, Play, Headphones, Pencil, Trash2} from '@lucide/svelte'
  import demo from '../../../docs/examples/m3f2/demo.json'
  import {management,StandError} from '../management'
  import {type Draft,type Report,type Item,type Kind,type Rule,arms,component,summary,uses,key,declarations,affected,diagnostic} from './model'
  import Form from './Form.svelte'
  import './editor.css'

  const base:Draft={catalog:demo,copies:[]}
  let draft=$state.raw<Draft>(base), previous=$state.raw<Draft>(), report=$state.raw<Report>()
  let tab=$state(0), busy=$state(false), error=$state(''), message=$state('')
  let modal=$state.raw<Item>(), changes=$state<HTMLDialogElement>(), reset=$state<HTMLDialogElement>()
  const c=$derived(draft.catalog)
  const delta=$derived(declarations(base,draft))
  const copies=$derived(report?.copies.copies??[])
  let generation=0
  async function check(d:Draft,query?:string):Promise<Report>{
    try{
      return await management(token,'draft',{copies:d.copies,catalog:JSON.stringify(d.catalog),query})
    }catch(e){
      if(e instanceof StandError)throw Error(e.status===413?'Запрос превышает 2 МиБ':e.status===401?'Войдите заново':diagnostic(e.message))
      throw Error('Локальный API недоступен. Повторите проверку.')
    }
  }
  let {token,active}:{token:string;active:boolean}=$props()
  // A modal stays in the browser's top layer even when its parent is hidden.
  $effect(()=>{
    if(!active){reset?.close();changes?.close()}
  })
  async function commit(next:Draft,action='Изменение сохранено в черновике',clearUndo=false){
    const id=++generation
    busy=true;error=message=''
    try{
      const result=await check(next)
      if(id!==generation)return
      if(clearUndo)previous=undefined
      else if(next!==draft && declarations(draft,next).length)previous=draft
      draft=next; report=result;modal=undefined;message=action
    }catch(e){if(id===generation)error=(e as Error).message}
    finally{if(id===generation)busy=false}
  }
  function close(){generation++;modal=undefined;busy=false;error=''}
  function edit(kind:Kind,id='',service?:string){
    close();message='';modal={kind,id,service}
  }
  function change(r:Rule,offset=0){
    const d=structuredClone(draft)
    const i=c.bindings.indexOf(r),rows=d.catalog.bindings
    if(!offset)rows[i].enabled=!r.enabled
    else [rows[i],rows[i+offset]]=[rows[i+offset],rows[i]]
    void commit(d)
  }
  onMount(()=>{void commit(base,'',true);return ()=>{generation++}})
</script>

<div class="draft">
  <div class="card strip banner">
    <div><b><Pencil size={16}/> Локальный черновик</b>
      <small>Только в этой вкладке. После перезагрузки правки исчезнут. Brume не изменяется.</small>
    </div>
    <div class="actions">
      {#if previous}<button disabled={busy} onclick={()=>commit(previous!,'Последняя правка отменена',true)}><Undo2 size={16}/>Отменить</button>{/if}
      <button disabled={busy} onclick={()=>reset?.showModal()}><RotateCcw size={16}/>Сбросить</button>
      <button class="minor" disabled={!report||busy} onclick={()=>changes?.showModal()}><GitCompare size={16}/>Изменения · {delta.length}</button>
    </div>
  </div>
  <dialog bind:this={reset} aria-label="Сбросить черновик">
    <h2>Сбросить черновик?</h2><p>Все правки и импортированные копии исчезнут. Вернутся пять исходных правил.</p>
    <div class="actions"><button onclick={()=>reset?.close()}>Отмена</button>
      <button class="refresh" onclick={()=>{reset?.close();void commit(base,'Исходный пример восстановлен',true)}}>Восстановить пример</button>
    </div>
  </dialog>
  {#if !modal && error}<p role="alert">{error} · Правка не принята. <button onclick={()=>commit(draft,'Проверено')}>Проверить снова</button></p>{/if}
  {#if report}
    <div class="strip tabs">
      <div class="seg">
        {#each [{icon:Boxes,name:'Сервисы'},{icon:List,name:'Списки'},{icon:Layers,name:'Стратегии'}] as t,i}
          <button aria-pressed={tab===i} onclick={()=>{tab=i;message=''}}><t.icon size={16}/>{t.name}</button>
        {/each}
      </div>
      {#if tab===0}<button class="refresh" disabled={busy} onclick={()=>edit('services')}><Plus size={17}/>Сервис</button>
      {:else if tab===1}<div class="actions"><button class="minor" disabled={busy} onclick={()=>edit('ip_lists')}>+ Список IP</button><button class="refresh" disabled={busy} onclick={()=>edit('domain_lists')}>+ Список доменов</button></div>
      {:else}<button class="refresh" disabled={busy} onclick={()=>edit('strategies')}><Plus size={17}/>Добавить стратегию</button>{/if}
    </div>
    <div class="strip status" role="status">
      {#if busy}Проверяем в Rust…
      {:else if !error}<span><CheckCircle2 size={16}/>{message||'Каталог проверен'} · активных правил: {report.project.profiles.length}</span>
        <button onclick={()=>changes?.showModal()}>Адаптер: {report.project.status} · устройство не проверено <ChevronRight size={14}/></button>
      {/if}
    </div>
    {#if tab===0}
      {#each c.services as s}
        <section class="card service">
          <div class="strip">
            <h2><span class="symbol" class:yt={s.id==='youtube'}>{#if s.id==='youtube'}<Play size={16} fill="currentColor"/>{:else if s.id==='discord'}<Headphones size={19}/>{:else}<Boxes size={19}/>{/if}</span>
              {s.name}<button class="icon" aria-label={'Изменить сервис '+s.name} disabled={busy} onclick={()=>edit('services',s.id)}><Pencil size={15}/></button>
            </h2>
            <div class="actions"><button disabled={busy} onclick={()=>edit('components','',s.id)}>+ Компонент</button><button class="minor" disabled={busy} onclick={()=>edit('bindings','',s.id)}>+ Правило</button></div>
          </div>
          <div class="chips">Компоненты:
            {#each s.components as x}<button disabled={busy} onclick={()=>edit('components',x.id,s.id)}>{x.id} <Pencil size={12}/></button>{/each}
          </div>
          <div class="grid head"><span>Порядок</span><span>Компонент</span><span>Фильтр</span><span>Цели</span><span>Стратегия</span><span>Статус</span></div>
          {#each c.bindings as r,i}
            {#if r.service_id===s.id}
              {@const x=component(c,r)}
              {@const strategy=c.strategies.find(t=>t.id===r.strategy_id)!}
              <div class="grid" class:off={!r.enabled}>
                <div class="order">{i+1}
                  <button aria-label={'Выше '+r.id} disabled={busy||i===0} onclick={()=>change(r,-1)}><ArrowUp size={15}/></button>
                  <button aria-label={'Ниже '+r.id} disabled={busy||i===c.bindings.length-1} onclick={()=>change(r,1)}><ArrowDown size={15}/></button>
                </div>
                <div><b>{x.id}</b><small>Приоритет {r.priority}</small></div>
                <span><b class="tag" class:udp={r.filter.transport==='udp'}>{r.filter.transport.toUpperCase()}</b> {r.filter.port} {r.filter.protocol?.toUpperCase()??''}</span>
                <span class="targets">{arms(x).map(t=>summary(t)).join(' ИЛИ ')}{#if r.exclude}<small>Кроме: {summary(r.exclude,'exclude')}</small>{/if}</span>
                <button class="link" disabled={busy} onclick={()=>edit('strategies',strategy.id)}>{strategy.id} · №{strategy.group}</button>
                <div class="actions">
                  <button class="switch" role="switch" aria-checked={r.enabled} aria-label={'Включено '+r.id} disabled={busy} onclick={()=>change(r)}></button>
                  <button aria-label={'Детали '+r.id} disabled={busy} onclick={()=>edit('bindings',r.id)}><ChevronRight size={19}/></button>
                </div>
              </div>
            {/if}
          {/each}
          {#if !c.bindings.some(r=>r.service_id===s.id)}<p>Правил пока нет. Добавьте первое правило.</p>{/if}
          {#if s.id==='discord'}<small class="foot">Discord Voice · IP-адреса и порт 55000 в примере синтетические.</small>{/if}
        </section>
      {:else}<section class="card">Начните с кнопки «+ Сервис» и создайте первый компонент.</section>{/each}
      <small>↑ ↓ меняют общий порядок правил. При одинаковом приоритете первым проверяется меньший номер.</small>
    {:else if tab===1}
      {#each ['domain_lists','ip_lists'] as k}
        {@const kind=k==='domain_lists'?'domain_lists':'ip_lists'}
        <section class="card"><h2>{kind==='domain_lists'?'Домены':'IP и сети'} · {c[kind].length}</h2>
          {#if kind==='domain_lists'}<small>= означает точное имя. Остальные записи включают поддомены.</small>{/if}
          {#each c[kind] as list}
            {@const item={kind:kind as Kind,id:list.id}}
            <div class="strip row">
              <div><b>{list.id}</b><small>{'domains' in list?summary(list):list.networks.join(', ')}</small>
                <small>{uses(c,item).map(key).join(' · ')||'Нет ссылок'} · правил: {affected(c,item).length}</small>
              </div><button class="minor" disabled={busy} onclick={()=>edit(kind,list.id)}>Изменить</button>
            </div>
          {/each}
        </section>
      {/each}
    {:else}
      <section class="card"><h2>Стратегии · {c.strategies.length}</h2>
        {#each c.strategies as s}
          {@const copy=copies.find(x=>x.id===s.copy_id)!}
          {@const group=copy.groups[s.group-1]}
          <div class="strip row"><div><b>{s.id}</b><small>{s.copy_id} · группа {s.group}</small></div>
            <span>{group.filters.map(f=>`${f.protocol}/${f.port}`).join(', ')} · {copy.parse}</span>
            <span>Правил: {uses(c,{kind:'strategies',id:s.id}).length}</span>
            <button class="minor" disabled={busy} onclick={()=>edit('strategies',s.id)}>Детали</button>
          </div>
        {/each}
      </section>
      <section class="card"><h2>Копии .args · {copies.length} / 16</h2>
        {#each copies as copy}
          <div class="strip row"><span>{copy.id} · групп: {copy.groups.length} · {copy.parse}</span>
            {#if copy.id==='demo'}<small>База сравнения</small>{:else}<button class="danger" disabled={busy} onclick={()=>edit('copies',copy.id)}><Trash2 size={15}/>Удалить</button>{/if}
          </div>
        {/each}
      </section>
    {/if}
    <dialog bind:this={changes} aria-label="Изменения">
      <div class="strip"><h2>Изменения</h2><button onclick={()=>changes?.close()}>Закрыть</button></div>
      <h3>Каталог и копии</h3>
      {#each delta as line}<p>{line}</p>{:else}Исходный пример{/each}
      <h3>Активный план · Rust</h3>
      {#each report.diff.changes as change}<p><b>{change.binding_id}</b> · {change.fields.join(', ')}</p>{:else}Изменений привязок нет{/each}
      {#each report.diff.evaluation_order??[] as order}
        <div class="box">Порядок проверки · {order.transport}/{order.port} · приоритет {order.priority}
          <p>Было: {order.before.join(' → ')}</p>Стало: {order.after.join(' → ')}
          <small>Перестановка кандидатов сама по себе не меняет стратегию.</small>
        </div>
      {/each}
      <h3>Ограничения адаптера · {report.project.status}</h3>
      <small>Устройство не проверено. unknown — недостаточно сведений, unsupported — вне контракта проекции.</small>
      {#each report.project.profiles as row}
        <details><summary>{row.binding_id}</summary>
          {#if row.warning}<p>{row.warning}</p>{/if}
          {#each Object.entries(row.checks) as [field,x]}<p>{field}: <b>{x.status}</b> · {x.reason}</p>{/each}
        </details>
      {/each}
      <details><summary>JSON · полное сравнение и проекция</summary><pre>{JSON.stringify([report.diff,report.project],null,2)}</pre></details>
    </dialog>
    {#if modal}
      {#key modal}
        <Form {active} item={modal} {draft} {copies} {check} {edit} {close} {busy} {error} save={commit}/>
      {/key}
    {/if}
  {:else if busy}<p>Загружаем пример…</p>{/if}
</div>
