<script lang="ts">
  import {ArrowUp,ArrowDown,Plus,X} from '@lucide/svelte'
  import {bytes,kind,spec,supported,outputs,initial,marker,type Position as Point,type Param,type Draft,type Methods,type Argument} from './model.ts'
  import Position from './Position.svelte'
  let {p,group='',draft,index,catalog,issue=''}:{p:Param;group?:string;draft:Draft;index:number;catalog:Methods;issue?:string}=$props()
  const step=$derived(draft.steps[index])
  const f=$derived(spec(p)), type=$derived(kind(p))
  const args=$derived(group?step.group_arguments?.find(g=>g.group===group)?.arguments:step.arguments)
  const arg=$derived(args?.find(a=>a.key===p.key))
  const v=$derived(arg?.value)
  const points=$derived((Array.isArray(v)?v:[]) as Point[])
  const obj=$derived((v??{}) as Record<string,string|number|null>)
  const values=$derived((Array.isArray(v)?v:[]) as string[])
  const link=$derived(step.inputs?.find(i=>i.key===p.key))
  const sources=$derived(outputs(draft.steps.slice(0,index),catalog).filter(o=>o.name))
  const source=$derived(sources.find(o=>o.step===link?.step_id&&o.name===v))
  const required=$derived(p.required&&(!group||!!args?.length))
  const disabled=$derived(p.transports&&!p.transports.includes(draft.transport)?'Только '+p.transports.join('/').toUpperCase():
    f.payload&&!f.payload.events.some(([event])=>event===draft.event)?'Недоступно для этого события':'')
  const bounds=$derived(f.range??f.unsigned??f.aligned??{min:-2147483648,max:2147483647})
  const dep=$derived(p.dependency==='none'?undefined:p.dependency)
  const num=(input:HTMLInputElement)=>input.value===''?null:input.valueAsNumber
  function set(value:unknown){
    if(arg){arg.value=value;return}
    let a:Argument[]|undefined=args
    if(!a){
      const g={group,arguments:[] as Argument[]}
      if(!step.group_arguments)step.group_arguments=[]
      step.group_arguments.push(g)
      a=g.arguments
    }
    a.push({key:p.key,value})
    if(type==='resource'){
      if(!step.inputs)step.inputs=[]
      step.inputs.push({key:p.key,source:'external'})
    }
  }
  function clear(){
    if(!args)return
    args.splice(args.findIndex(a=>a.key===p.key),1)
    if(group&&!args.length){
      step.group_arguments=step.group_arguments?.filter(g=>g.group!==group)
      if(!step.group_arguments?.length)delete step.group_arguments
    }
    if(type==='resource'){
      step.inputs=step.inputs?.filter(i=>i.key!==p.key)
      if(!step.inputs?.length)delete step.inputs
    }
  }
  function selectSource(id:string){
    if(!link)return
    const o=sources.find(x=>x.step===id)
    if(o){link.source='step';link.step_id=o.step;set(o.name)}
    else {link.source='external';delete link.step_id;set('')}
  }
  function move(i:number,d:number){
    const a=points.slice()
    const [point]=a.splice(i,1)
    a.splice(i+d,0,point);set(a)
  }
</script>
<div class="field" data-field={group?`${group}.${p.key}`:p.key} data-kind={type}>
  <div class="between">
    {#if !supported(p)}
      <b>{p.name}</b>
    {:else if type==='flag'}
      <label class="grow">{p.name}
        <select aria-label={p.name} disabled={!!disabled&&!arg} value={arg?String(v):''} onchange={e=>e.currentTarget.value===''?clear():set(e.currentTarget.value==='true')}>
          <option value="">Не задано</option><option value="true">Да</option><option value="false">Нет</option>
        </select>
      </label>
    {:else}
      <label class="row grow"><input type="checkbox" checked={!!arg} disabled={!!disabled&&!arg||!group&&required&&!!arg}
        onchange={e=>e.currentTarget.checked?set(initial(p)):clear()}/>{p.name}{p.required?' *':''}</label>
    {/if}
    <code>{p.key}</code>
  </div>
  {#if !supported(p)}
    <small>Недоступно: {f.unsupported??'Неизвестный тип поля. Сохранение заблокировано.'}</small>
  {:else if disabled}<small>{disabled}. {arg?'Снимите параметр или измените контекст.':''}</small>
  {:else if arg}
    <div class="controls">
      {#if type==='positions'}
        {#each points as x,i}
          <div class="row wrap">
            <Position value={x} {catalog} event={draft.event} label={`${p.key} ${i+1}`} set={y=>set(points.map((z,j)=>i===j?y:z))}/>
            {#if points.length>1}
              <button aria-label="Точка выше" class="icon" disabled={!i} onclick={()=>move(i,-1)}><ArrowUp/></button>
              <button aria-label="Точка ниже" class="icon" disabled={i===points.length-1} onclick={()=>move(i,1)}><ArrowDown/></button>
            {/if}
            {#if points.length>(f.positions?.min??1)||!p.required}
              <button class="icon" aria-label="Удалить точку" onclick={()=>points.length===1?clear():set(points.filter((_,j)=>i!==j))}><X/></button>
            {/if}
          </div>
        {/each}
        {#if points.length<f.positions!.max}<button class="link" onclick={()=>set([...points,marker()])}><Plus/>Добавить точку</button>{/if}
      {:else if type==='position'}
        <Position value={v as Point} {catalog} event={draft.event} label={p.key} set={set}/>
      {:else if f.urgent_pointer}
        <select aria-label="Вид urp" value={typeof v==='string'?v:v!==null&&typeof v==='object'?'position':'number'}
          onchange={e=>set(e.currentTarget.value==='position'?{position:marker()}:e.currentTarget.value==='number'?null:e.currentTarget.value)}>
          {#each Object.entries(f.urgent_pointer.boundaries) as [key,name]}<option value={key}>{name} · {key}</option>{/each}
          <option value="number">Число</option><option value="position">Маркер и смещение</option>
        </select>
        {#if v!==null&&typeof v==='object'}
          <Position urgent value={(v as {position:Point}).position} {catalog} event={draft.event} label={p.key} set={position=>set({position})}/>
        {:else if typeof v!=='string'}
          <input aria-label="Число urp" type="number" min={f.urgent_pointer.numeric.min} max={f.urgent_pointer.numeric.max} value={v??''} oninput={e=>set(num(e.currentTarget))}/>
        {/if}
      {:else if f.choice}
        <select aria-label={p.key} value={v} onchange={e=>set(e.currentTarget.value)}>{#each f.choice as option}<option>{option}</option>{/each}</select>
      {:else if f.choices||f.payload}
        {#each [...new Set([...(f.choices??f.payload![draft.transport]),...values])] as item}
          <label class="option"><input type="checkbox" checked={values.includes(item)} onchange={e=>set(e.currentTarget.checked?[...values,item]:values.filter(x=>x!==item))}/>{item}</label>
        {/each}
        {#if f.payload}
          {@const must=f.payload.events.find(([event])=>event===draft.event)?.[1]}
          {#if must}<small>Для события требуется {must}.</small>{/if}
        {/if}
      {:else if f.tls_mod}
        {@const mods=v as {kind:string;hostname?:string}[]}
        {#each f.tls_mod as mod}
          {@const item=mods.find(x=>x.kind===mod.kind)}
          <label class="option"><input type="checkbox" checked={!!item} onchange={e=>set(e.currentTarget.checked?
            [...mods,mod.requires_hostname?{kind:mod.kind,hostname:''}:{kind:mod.kind}]:mods.filter(x=>x.kind!==mod.kind))}/>{mod.kind}</label>
          {#if item&&mod.requires_hostname}<input aria-label="Имя SNI" placeholder="www.example.com" value={item.hostname} oninput={e=>item.hostname=e.currentTarget.value}/>{/if}
        {/each}
      {:else if f.auto_ttl}
        <div class="row wrap">{#each Object.entries(f.auto_ttl) as [key,[min,max]]}
          <label class="grow">{key}<input type="number" {min} {max} value={obj[key]??''} oninput={e=>set({...obj,[key]:num(e.currentTarget)})}/></label>
        {/each}</div>
      {:else if f.cutoff}
        <div class="row"><select aria-label="Счётчик" value={obj.mode} onchange={e=>set({...obj,mode:e.currentTarget.value})}>
          {#each f.cutoff.modes as m}<option value={m.mode}>{m.name} · {m.mode}</option>{/each}
        </select><input type="number" aria-label="Порог" min={f.cutoff.min} max={f.cutoff.max} value={obj.value??''} oninput={e=>set({...obj,value:num(e.currentTarget)})}/></div>
      {:else if type==='resource'}
        <select aria-label={'Источник · '+p.key} value={link?.source==='step'?source?.step??'!':''} onchange={e=>selectSource(e.currentTarget.value)}>
          {#if link?.source==='step'&&!source}<option disabled value="!">Выберите источник заново</option>{/if}
          <option value="">Внешний ресурс</option>
          {#each sources as o}<option value={o.step}>Результат шага {o.n} · {o.name}</option>{/each}
        </select>
        {#if link?.source==='external'}
          <input aria-label={'Имя ресурса · '+p.key} placeholder="Имя шаблона" value={v} oninput={e=>set(e.currentTarget.value)}/>
          <small>Только ссылка. Загрузка файлов будет доступна позже. Наличие ресурса неизвестно.</small>
        {/if}
      {:else if ['bytes','hostname','interface','output_resource'].includes(type)}
        <input aria-label={p.key} value={v} oninput={e=>set(e.currentTarget.value)}/>
        {#if f.bytes||f.interface}<small>UTF-8 · {bytes(String(v))} / {f.bytes??f.interface?.max_bytes} байт</small>{/if}
        {#if type==='output_resource'}
          {@const consumers=draft.steps.flatMap((s,i)=>s.inputs?.some(l=>l.step_id===step.id)?[i+1]:[])}
          <small>Результат шага {index+1}. Используют шаги: {consumers.join(', ')||'нет'}.</small>
        {/if}
      {:else if type!=='flag'}
        <input type="number" aria-label={p.key} min={bounds.min} max={bounds.max} step={f.aligned?.multiple_of??1}
          value={v??''} oninput={e=>set(num(e.currentTarget))}/>
        <small>{bounds.min} … {bounds.max}{f.aligned?` · кратно ${f.aligned.multiple_of}`:''}</small>
      {/if}
      {#if ['position','positions'].includes(type)}<small>Число задаёт позицию в сообщении без нуля. Для маркера задайте смещение со знаком в байтах.</small>{/if}
      {#if p.description}<small>{p.description}</small>{/if}
      {#if dep?.exclusive}<small>Не совмещайте с {dep.exclusive}.</small>{/if}
      {#if dep?.requires_true}<small>Для включения требуется {dep.requires_true} = Да.</small>{/if}
      {#if dep?.requires_choice}<small>Требуется {dep.requires_choice.key} = {dep.requires_choice.value}.</small>{/if}
      {#if dep?.disjoint}<small>Значения не должны повторяться в {dep.disjoint}.</small>{/if}
    </div>
  {/if}
  {#if issue}<small class="warning">{issue}</small>{/if}
</div>
