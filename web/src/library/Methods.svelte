<script lang="ts">
  import {Search,ChevronRight} from '@lucide/svelte'
  import {available,contextFor,events,makeStep,spec,type Methods,type Context,type Method} from './model.ts'
  import Tile from './Tile.svelte'
  import Preview from './Preview.svelte'
  import Modal from './Modal.svelte'
  let {catalog,context,choose,active=true}:{catalog:Methods;context?:Context;choose:(m:Method)=>void;active?:boolean}=$props()
  let search=$state(''), category=$state('')
  let selected=$state<Method>()
  let groups=$state(false)
  const parameters=$derived(catalog.group_catalog.groups.flatMap(g=>g.parameters))
  const list=$derived(catalog.methods.filter(m=>(!category||category===m.category)&&
    [m.name,m.id,m.description,m.category].join(' ').toLowerCase().includes(search.toLowerCase().trim()))
    .sort((a,b)=>context?Number(available(b,context))-Number(available(a,context)):0))
  const conditions=(m:Method)=>`${m.transports.join(' / ').toUpperCase()} · ${m.events.map(e=>events[e]).join(', ')||'любое допустимое событие'}`
</script>
<div class="row wrap">
  <div class="search grow"><Search/><input type="search" aria-label="Найти метод" placeholder="Найти метод" bind:value={search}/></div>
  <select class="auto" aria-label="Категория" bind:value={category}><option value="">Все категории</option>
    {#each [...new Set(catalog.methods.map(m=>m.category))] as cat}<option>{cat}</option>{/each}
  </select>
  {#if !context}<button class="soft" onclick={()=>groups=true}>Общие параметры · {parameters.filter(p=>!spec(p).unsupported).length} из {parameters.length}</button>{/if}
</div>
<p>Найдено: {list.length} из {catalog.methods.length}</p>
<div class="method-grid space">
  {#each list as m (m.id)}
    {@const allowed=!context||available(m,context)}
    <div class="method-card panel" data-method={m.id}>
      <div class="between"><Tile method={m}/><span class="tag">{m.transports.join(' / ').toUpperCase()}</span></div>
      <b>{m.name}</b><code>{m.id}</code><p>{m.description}</p>
      {#if !allowed}<small>Требуется {conditions(m)}</small>{/if}
      <div class="between wrap bottom">
        <button class="link" onclick={()=>selected=m}>Подробнее <ChevronRight/></button>
        {#if context}<button disabled={!allowed} class="soft small" onclick={()=>choose(m)}>Добавить шаг</button>{/if}
      </div>
    </div>
  {/each}
</div>
{#if active && (selected||groups)}
  {@const method=selected}
  <Modal title={method?.name??'Общие параметры'} close={()=>{selected=undefined;groups=false}}>
    {#if method}
      {@const sample=makeStep(method,'sample')}
      <small>{conditions(method)}</small>
      <Preview method={method} step={sample} steps={[sample]} context={contextFor(method)}/>
      {#if !context||available(method,context)}
        <button class="primary" onclick={()=>{choose(method);selected=undefined}}>{context?'Добавить шаг':'Создать стратегию'}</button>
      {:else}<p>Для добавления измените контекст стратегии.</p>{/if}
      <h3>Собственные поля · {method.parameters.length}</h3>
      {#each method.parameters as param}<div class="between"><span>{param.name}{param.required?' *':''}</span><code>{param.key}</code></div>{/each}
    {/if}
    {#each catalog.group_catalog.groups.filter(g=>!method||method.groups.includes(g.id)) as g}
      <details><summary>{g.name} · {g.parameters.length}</summary><div>
        {#each g.parameters as p}<div class="field"><b>{p.name}</b> <code>{p.key}</code><small>{p.description}</small>
          {#if spec(p).unsupported}<p class="warning">Недоступно: {spec(p).unsupported}</p>{/if}</div>{/each}
      </div></details>
    {/each}
  </Modal>
{/if}
