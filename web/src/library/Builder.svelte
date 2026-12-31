<script lang="ts">
  import {Plus,Trash2,CircleCheck,ChevronRight} from '@lucide/svelte'
  import {available,brokenLink,bytes,choices,contextName,events,makeStep,spec,supported,type Draft,type Method,type Methods,type Pair} from './model.ts'
  import {Problem,message,type Client,type Diagnostic} from './client.ts'
  import Preview from './Preview.svelte'
  import Modal from './Modal.svelte'
  import Field from './Field.svelte'
  import Picker from './Methods.svelte'
  let {draft,base,catalog,api,busy,active,save,startPicker,origin,stale}:{
    draft:Draft;base?:Pair;catalog:Methods;api:Client;busy:boolean;active:boolean;startPicker:boolean;origin?:string;stale:boolean
    save:(data:Draft,base?:Pair)=>void
  }=$props()
  let index=$state(0)
  let picker=$state(false)
  let began=false
  $effect(()=>{if(!began){began=true;picker=startPicker}})
  const step=$derived(draft.steps[index])
  const find=(id:string)=>catalog.methods.find(m=>m.id===id)!
  const method=$derived(step&&find(step.method))
  const raw=$derived(JSON.stringify(draft))
  const problems=$derived(draft.steps.map((s,i)=>{
    const m=find(s.method)
    if(!m||!available(m,draft))return 'Метод недоступен. Измените транспорт или событие либо удалите шаг.'
    const params=[...m.parameters,...catalog.group_catalog.groups.filter(g=>m.groups.includes(g.id)).flatMap(g=>g.parameters)]
    if(params.some(p=>!supported(p)&&!spec(p).unsupported))return 'Тип поля не поддерживается. Обновите редактор.'
    return brokenLink(draft.steps,catalog,i)
  }))
  const local=$derived(!draft.name.trim()?'Введите название стратегии.':bytes(draft.name)>128?'Сократите название до 128 байт.':
    bytes(draft.description??'')>1024?'Сократите описание до 1024 байт.':!draft.steps.length?'Добавьте первый шаг стратегии.':
    problems.some(Boolean)?`Шаг ${problems.findIndex(Boolean)+1}. ${problems.find(Boolean)}`:'')
  let result=$state<{raw:string;error?:Diagnostic}>()
  let retry=$state(0)
  const current=$derived(result?.raw===raw?result:undefined)
  const diag=$derived(current?.error)
  const valid=$derived(!local&&!!current&&!diag)
  const issue=$derived(diag&&(diag.step_id===step?.id||diag.step_number===index+1)?diag:undefined)
  $effect(()=>{
    const snapshot=raw
    void retry
    if(local||!active)return
    let live=true
    const timer=setTimeout(async()=>{
      try{
        await api.request('validate',{strategy:JSON.parse(snapshot)})
        if(live)result={raw:snapshot}
      }catch(e){
        if(live)result={raw:snapshot,error:e instanceof Problem?{...e.data,message:message(e)}:{code:'lost',message:message(e)}}
      }
    },260)
    return ()=>{live=false;clearTimeout(timer)}
  })
  function add(m:Method){
    if(!available(m,draft)||draft.steps.length>=32)return
    draft.steps.push(makeStep(m,crypto.randomUUID()))
    index=draft.steps.length-1
    picker=false
    window.scrollTo(0,0)
  }
  function move(delta:number){
    const [s]=draft.steps.splice(index,1)
    if(delta){index+=delta;draft.steps.splice(index,0,s)}
    else index=Math.max(0,index-1)
  }
</script>
<div class="between intro wrap">
  <div><h1>Конструктор</h1><p>Черновик · {contextName(draft)}</p></div>
  <div class="row wrap">
    {#if base}<button disabled={!valid||busy} onclick={()=>save(JSON.parse(raw))}>Сохранить как отдельную</button>{/if}
    <button class="primary" disabled={!valid||busy||stale} onclick={()=>save(JSON.parse(raw),base)}>
      <CircleCheck/>{base?'Сохранить новую версию':'Сохранить в библиотеку'}
    </button>
  </div>
</div>
<fieldset class="edit-grid" disabled={busy}>
  <section class="panel pad left">
    <label>Название стратегии<input class="space" bind:value={draft.name}/></label>
    <small>{bytes(draft.name)} / 128 байт</small>
    <details class="space"><summary>Описание и контекст</summary>
      <div class="stack">
        <label>Описание<textarea value={draft.description??''} oninput={e=>{if(e.currentTarget.value)draft.description=e.currentTarget.value;else delete draft.description}}></textarea>
          <small>{bytes(draft.description??'')} / 1024 байта</small></label>
        <label>Транспорт<select value={draft.transport} onchange={e=>{
          draft.transport=e.currentTarget.value==='tcp'?'tcp':'udp'
          if(!choices[draft.transport].includes(draft.event))draft.event='data'
        }}><option value="tcp">TCP</option><option value="udp">UDP</option></select></label>
        <label>Событие<select bind:value={draft.event}>{#each choices[draft.transport] as event}<option value={event}>{events[event]} · {event}</option>{/each}</select></label>
      </div>
    </details>
    <h3 class="space">Порядок шагов</h3>
    {#each draft.steps as s,i (s.id)}
      <button class="step" class:selected={i===index} onclick={()=>index=i}>
        <span class="num">{i+1}</span><span class="grow"><strong>{find(s.method)?.name??s.method}</strong><small>{s.method}</small>
          {#if problems[i]||diag?.step_number===i+1}<small class="warning">Проверьте шаг</small>{/if}</span><ChevronRight/>
      </button>
    {/each}
    <button class="soft full space" disabled={draft.steps.length>=32} onclick={()=>picker=true}><Plus/>Добавить шаг</button>
    {#if draft.steps.length>=32}<small>Достигнут предел в 32 шага.</small>{/if}
    <small class="space">{origin?`Для правила «${origin}». `:''}Назначения сохраняются отдельно.</small>
    <small role="status">{valid?'Структура проверена · Не проверялась в работе':!local&&!diag?'Проверяем структуру…':''}</small>
  </section>
  <section class="stack">
    {#if stale}<p class="warning">Открытая версия устарела. Сохраните черновик как отдельную стратегию или откройте последнюю версию из библиотеки.</p>{/if}
    {#if local||diag}
      <div class="warning" role="alert">{local||`${diag?.step_number?'Шаг '+diag.step_number+'. ':''}${diag?.message}`}
        {#if !local&&diag?.path}<small>{diag.path}</small>{/if}
        {#if !local&&diag}<button class="link" onclick={()=>{result=undefined;retry++}}>Повторить проверку</button>{/if}
      </div>
    {/if}
    {#if step&&method}
      {#key step.id}
        <div class="panel pad">
          <div class="between wrap"><div class="kicker">Шаг {index+1} из {draft.steps.length}</div>
            <div class="row">
              {#if index}<button class="small" onclick={()=>move(-1)}>Выше</button>{/if}
              {#if index<draft.steps.length-1}<button class="small" onclick={()=>move(1)}>Ниже</button>{/if}
              <button class="icon" aria-label="Удалить шаг" onclick={()=>move(0)}><Trash2/></button>
            </div>
          </div>
          <h2>{method.name}</h2>
          <Preview {step} {method} context={draft} steps={draft.steps} invalid={problems[index]||issue?.message}/>
        </div>
        <div class="panel pad"><h3>Параметры метода</h3>
          {#each method.parameters as p (p.key)}
            {@const n=step.arguments.findIndex(a=>a.key===p.key)}
            {@const link=step.inputs?.findIndex(a=>a.key===p.key)}
            <Field {p} {draft} {index} {catalog} issue={issue?.path&&(issue.path.includes(`.arguments[${n}]`)||issue.path.includes(`.inputs[${link}]`))?issue.message:''}/>
          {:else}<p>Собственных параметров нет.</p>{/each}
        </div>
        {#if method.groups.length}
          <div class="panel pad"><h3>Общие параметры</h3><p>Дополнительно для этого шага. Звёздочка — обязательно при использовании группы.</p>
            {#if issue?.path?.includes('group_arguments')}<p class="warning">{issue.message}</p>{/if}
            {#each catalog.group_catalog.groups.filter(g=>method.groups.includes(g.id)) as g (g.id)}
              <details class="space" data-group={g.id}><summary>{g.name} · {g.parameters.length}</summary><div>
                {#each g.parameters as p (p.key)}<Field {p} group={g.id} {draft} {index} {catalog}/>{/each}
              </div></details>
            {/each}
          </div>
        {/if}
        <details><summary>Параметры шага · {step.method}</summary><div><pre>{JSON.stringify(step,null,2)}</pre></div></details>
      {/key}
    {/if}
  </section>
</fieldset>
{#if picker&&active}
  <Modal wide title="Добавить метод" close={()=>picker=false}><Picker {catalog} context={draft} choose={add}/></Modal>
{/if}
