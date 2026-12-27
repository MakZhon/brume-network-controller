<script lang="ts">
  import {onMount,untrack} from 'svelte'
  import {X,Trash2} from '@lucide/svelte'
  import type {Strategy} from '../monitoring/contract'
  import {type Draft,type Item,type Report,type Kind,type Rule,type Component,type Ref,type Upload,
    uses,affected,remove,replacements,unique,names,key,compatible,arms} from './model'
  import Targets from './Targets.svelte'
  import Import from './Import.svelte'

  let {active,item,draft,copies,check,edit,close,save,busy,error}:{
    active:boolean;item:Item;draft:Draft;copies:Strategy[];check:(d:Draft,q?:string)=>Promise<Report>
    edit:(k:Kind,id:string,service?:string)=>void;close:()=>void;save:(d:Draft,message?:string)=>Promise<void>
    busy:boolean;error:string
  }=$props()
  const {kind,id,service}=untrack(()=>item)
  const c=untrack(()=>draft.catalog)
  const svc=c.services.find(x=>x.id===(kind==='services'?id:service))
  const original=svc?.components.find(x=>x.id===id)
  const initialRule=c.bindings.find(x=>x.id===id)
  const list=kind==='domain_lists'||kind==='ip_lists'?c[kind].find(x=>x.id===id):undefined
  const current=id?uses(c,{kind,id,service}):[]
  const last=kind==='components'&&svc?.components.length===1
  let dialog:HTMLDialogElement
  let deleting=$state(kind==='copies'), replacement=$state(''),localError=$state('')
  let name=$state(svc?.name??'')
  let ident=$state(id||unique(kind==='services'?'service':kind==='components'?'component':kind==='bindings'?'rule':kind==='strategies'?'strategy':'list',
    kind==='components'?svc!.components:kind==='copies'?[]:c[kind]))
  let first=$state('web')
  let groups=$state(structuredClone(original?arms(original):[{domains:[]}]))
  let values=$state(structuredClone(list??(kind==='domain_lists'?{domains:[]}:{networks:[]})))
  let ref=$state<Ref>(structuredClone(c.strategies.find(x=>x.id===id)??{id:'',copy_id:'',group:0}))
  let ready=$state(false),upload=$state<Upload>()
  let rule=$state<Rule>(structuredClone(initialRule??{id:'',service_id:service??'',component_id:svc?.components[0].id??'',
    filter:{transport:'tcp',port:443},priority:100,enabled:true,strategy_id:''}))
  const options=$derived(c.strategies.filter(s=>compatible(s,rule,copies)))
  const choices=$derived(replacements(c,id,copies))
  const related=$derived(c.services.find(x=>x.id===rule.service_id)?.components.find(x=>x.id===rule.component_id))
  let query=$state(''),explanation=$state<Report['explanation']>(),checking=$state(false)
  let seq=0
  // Suspend the modal during an M3C decision without losing unsaved fields.
  $effect(()=>{
    if(active)dialog.showModal()
    else dialog.close()
  })
  onMount(()=>()=>{seq++;dialog.close()})
  function jump(target:Item){edit(target.kind,target.id,target.service)}
  function put<T extends {id:string}>(rows:T[],x:T){
    if(id)rows[rows.findIndex(r=>r.id===id)]=x
    else rows.push(x)
  }
  function candidate(){
    const d=structuredClone(draft), a=d.catalog
    if(deleting){remove(d,item,copies,replacement);return d}
    if(kind==='services'){
      const s=a.services.find(s=>s.id===id)
      if(s)s.name=name
      else a.services.push({id:ident,name,components:[buildComponent(first)]})
    }else if(kind==='components'){
      put(a.services.find(s=>s.id===service)!.components,buildComponent(ident))
    }else if(kind==='bindings'){
      const r=$state.snapshot(rule)
      if(!r.filter.protocol)delete r.filter.protocol
      put(a.bindings,{...r,id:ident})
    }else if(kind==='strategies'){
      if(!ready)throw Error('Выберите распознанную группу')
      if(upload)d.copies.push($state.snapshot(upload))
      put(a.strategies,{...$state.snapshot(ref),id:ident})
    }else if(kind==='domain_lists' && 'domains' in values){
      put(a.domain_lists,{id:ident,domains:$state.snapshot(values.domains)})
    }else if(kind==='ip_lists' && 'networks' in values){
      put(a.ip_lists,{id:ident,networks:$state.snapshot(values.networks)})
    }
    return d
  }
  function buildComponent(value:string):Component{
    const data=$state.snapshot(groups)
    if(data.length===1&&!original?.selectors)return {...data[0],id:value}
    // A flat source also carries the component ID. Never leak it into an OR arm.
    return {id:value,selectors:data.map(t=>{const {id:unused,...rest}=t as Component;return rest})}
  }
  function submit(){
    localError=''
    try{void save(candidate(),deleting?`Удалено: ${key(item)}`:undefined)}
    catch(e){localError=(e as Error).message}
  }
  function invalidate(){seq++;checking=false;explanation=undefined;localError=''}
  async function explain(){
    invalidate()
    const v=seq
    checking=true
    try{
      const result=await check(candidate(),query?query:undefined)
      if(v===seq)explanation=result.explanation
    }catch(e){if(v===seq)localError=(e as Error).message}
    finally{if(v===seq)checking=false}
  }
  function example(){
    query=JSON.stringify({transport:rule.filter.transport,port:rule.filter.port,protocol:rule.filter.protocol||undefined,
      ...(rule.component_id==='voice'?{ip:'2001:db8:10::1'}:{domain:rule.service_id==='discord'?'discord.com':rule.component_id==='video'?'r1.googlevideo.com':'youtube.com'})})
    invalidate()
  }
</script>

<dialog bind:this={dialog} aria-label={names[kind]} oncancel={close}>
  <form autocomplete="off" onsubmit={e=>{e.preventDefault();submit()}} oninput={invalidate}>
    <div class="strip"><h2>{deleting?'Удалить':id?'Изменить':'Создать'} · {names[kind]}</h2>
      <button type="button" aria-label="Закрыть" onclick={close}><X size={20}/></button>
    </div>
    <fieldset disabled={busy}>
    {#if deleting}
      <p><b>{key(item)}</b>{kind==='services'?' · '+svc?.name:''}</p>
      {#if kind==='services'}<p>Вместе с компонентами: {svc?.components.map(x=>x.id).join(', ')}</p>{/if}
      <p>Удаление только из черновика. Остальные объекты, файлы и история сохранятся.</p>
      {#if current.length}
        <p>Зависимости · {current.length}. Откройте запись, чтобы изменить ссылку.</p>
        {@render links(current)}
        {#if kind==='strategies' && choices.length}
          <label>Заменить во всех правилах
            <select required bind:value={replacement}><option value="">Выберите замену</option>
              {#each choices as x}<option value={x.id}>{x.id} · {x.copy_id} №{x.group}</option>{/each}
            </select>
          </label>
        {:else}<p role="alert">{kind==='strategies'?'Нет общей совместимой замены. ':''}Сначала снимите все ссылки.</p>{/if}
      {:else if last}
        <p>Последний компонент. Удалить его можно только вместе с сервисом.</p>
        <button type="button" class="danger" onclick={()=>edit('services',service!)}>Перейти к удалению сервиса</button>
      {/if}
    {:else}
      {#if kind==='services'}<label>Название сервиса<input required maxlength="80" placeholder="Например, Медиатека" bind:value={name}/></label>{/if}
      <label>ID · {names[kind]} {service?' / '+service:''}
        <input required pattern={'[A-Za-z0-9_\\-]{1,48}'} maxlength="48" readonly={!!id} bind:value={ident}/>
      </label>
      {#if !id}<small>Уникальный ID: латинские буквы, цифры, дефис и подчёркивание.</small>{/if}
      {#if kind==='strategies'}
        <Import {draft} bind:ref {copies} {check} existing={!!id} bind:ready bind:upload/>
        {#if current.length}<h3>Назначено правилам</h3>{@render links(current)}{/if}
      {:else if kind==='domain_lists'||kind==='ip_lists'}
        {#if current.length}
          <p class="warn">Общий список. Изменятся условия правил: {affected(c,item).map(r=>r.id).join(', ')||'нет привязок'}.</p>
          {@render links(current)}
        {/if}
        <Targets bind:t={values} catalog={c} only={kind}/>
      {:else if kind==='components'||(kind==='services'&&!id)}
        {#if kind==='services'}<label>Первый компонент · ID<input required maxlength="48" bind:value={first}/></label>{/if}
        {#if current.length}<p>Общие цели для: {current.map(x=>x.id).join(', ')}</p>{/if}
        <small>В одном варианте домен и IP проверяются вместе. Между вариантами — ИЛИ.</small>
        {#each groups as group,i}
          <div class="box">
            <div class="strip"><b>{i?'ИЛИ · ':''}Вариант {i+1}</b>
              {#if groups.length>1}<button type="button" class="danger" onclick={()=>groups.splice(i,1)}>Убрать вариант</button>{/if}
            </div>
            <Targets bind:t={groups[i]} catalog={c}/>
          </div>
        {/each}
        <button class="minor" type="button" onclick={()=>groups.push({})}>+ Вариант ИЛИ</button>
      {:else if kind==='services'}
        <p>Компоненты: {svc?.components.map(x=>x.id).join(', ')}</p>
      {:else if kind==='bindings'}
        <div class="pair">
          <label>Сервис<select bind:value={rule.service_id} onchange={e=>rule.component_id=c.services.find(s=>s.id===e.currentTarget.value)!.components[0].id}>
            {#each c.services as s}<option value={s.id}>{s.name} · {s.id}</option>{/each}
          </select></label>
          <label>Компонент<select bind:value={rule.component_id}>
            {#each c.services.find(s=>s.id===rule.service_id)!.components as x}<option value={x.id}>{x.id}</option>{/each}
          </select></label>
        </div>
        {#if related}
          <div class="chips">
            <button type="button" onclick={()=>edit('components',rule.component_id,rule.service_id)}>Цели компонента</button>
            {#each arms(related) as t}
              {#each t.domain_list_ids??[] as v}<button type="button" onclick={()=>edit('domain_lists',v)}>@{v}</button>{/each}
              {#each t.ip_list_ids??[] as v}<button type="button" onclick={()=>edit('ip_lists',v)}>@{v}</button>{/each}
            {/each}
          </div>
          <small>При переходе к целям несохранённые изменения формы исчезнут.</small>
        {/if}
        <div class="pair">
          <label>Транспорт<select bind:value={rule.filter.transport} onchange={()=>delete rule.filter.protocol}><option value="tcp">TCP</option><option value="udp">UDP</option></select></label>
          <label>Порт<input type="number" required min="1" max="65535" bind:value={rule.filter.port}/></label>
          <label>Протокол<select bind:value={rule.filter.protocol}><option value={undefined}>Любой</option>
            {#if rule.filter.transport==='tcp'}<option value="tls">TLS</option><option value="http">HTTP</option>{:else}<option value="quic">QUIC</option>{/if}
          </select></label>
          <label>Приоритет<input type="number" min="0" max="4294967295" required bind:value={rule.priority}/></label>
        </div>
        <label>Стратегия<select required bind:value={rule.strategy_id}>
          <option value="">Выберите стратегию</option>
          {#if rule.strategy_id&&!options.some(x=>x.id===rule.strategy_id)}<option disabled value={rule.strategy_id}>{rule.strategy_id} · несовместима</option>{/if}
          {#each options as s}<option value={s.id}>{s.id} · {s.copy_id} №{s.group}</option>{/each}
        </select></label>
        <small>{!options.length?'Нет совместимых стратегий. Добавьте стратегию с нужным фильтром. ':''}M3A подтверждает один порт на транспорт. Меньший приоритет проверяется раньше.</small>
        <label class="check"><input type="checkbox" bind:checked={rule.enabled}/>Правило включено</label>
        {#if rule.exclude}
          <div class="box"><b>Исключить при любом совпадении</b>
            <Targets bind:t={rule.exclude} catalog={c} {invalidate}/>
            <button type="button" class="danger" onclick={()=>{delete rule.exclude;invalidate()}}>Убрать исключения</button>
          </div>
        {:else}<button class="minor" type="button" onclick={()=>{rule.exclude={};invalidate()}}>+ Исключения</button>{/if}
        <details>
          <summary>Диагностика · синтетический запрос</summary>
          <button type="button" onclick={example}>Заполнить пример</button>
          <label>Запрос JSON<textarea rows="3" bind:value={query}></textarea></label>
          <button type="button" class="minor" disabled={!query||checking} onclick={explain}>Проверить выбор</button>
          {#if explanation}<p><b>{explanation.outcome.decision} · {explanation.outcome.binding_id??'—'}</b> · {explanation.outcome.reason}</p>
            <pre>{JSON.stringify(explanation,null,2)}</pre>{/if}
        </details>
      {/if}
    {/if}
    </fieldset>
    {#if error||localError}<p role="alert">{ident} · {localError||error}</p>{/if}
    <div class="strip bottom">
      {#if id&&!deleting}
        <button type="button" class="danger" disabled={busy} onclick={()=>{deleting=true;invalidate()}}><Trash2 size={15}/>Удалить</button>
      {/if}
      <button type="button" onclick={close}>Отмена</button>
      {#if deleting}
        <button class="refresh red" disabled={busy||!!current.length&&!replacement||!!last}>{replacement?'Заменить и удалить':'Подтвердить удаление'}</button>
      {:else}
        <button class="refresh" disabled={busy||kind==='strategies'&&!ready||kind==='bindings'&&!options.some(x=>x.id===rule.strategy_id)}>{busy?'Проверка…':id?'Сохранить':'Добавить'}</button>
      {/if}
    </div>
  </form>
</dialog>
{#snippet links(items:Item[])}
  {#each items as dep}
    <button class="minor" type="button" onclick={()=>jump(dep)}>{key(dep)}
      {dep.kind==='bindings'&&!c.bindings.find(r=>r.id===dep.id)?.enabled?' · выключено':''}
      {dep.kind==='bindings'&&kind.endsWith('_lists')?' · исключения':''}
    </button>
  {/each}
{/snippet}
