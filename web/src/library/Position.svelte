<script lang="ts">
  import type {Methods,Position,EventName} from './model.ts'
  let {value,catalog,event,set,label,urgent=false}:{value:Position;catalog:Methods;event:EventName;set:(v:Position)=>void;label:string;urgent?:boolean}=$props()
  const selected=$derived(value&&typeof value==='object'?value.marker:'')
  const markers=$derived(catalog.position_catalog.markers)
</script>
<div class="row position grow">
  <select aria-label={'Тип позиции · '+label} value={selected}
    onchange={e=>set(e.currentTarget.value?{marker:e.currentTarget.value,offset:0}:null)}>
    {#if !urgent}<option value="">Число</option>{/if}
    {#each markers as mark}
      <option value={mark.id} disabled={event!=='data'&&!mark.contexts.includes(event)}>{mark.name} · {mark.id}</option>
    {/each}
  </select>
  {#if value&&typeof value==='object'}
    <input type="number" aria-label={'Смещение · '+label} min="-32768" max="32767" value={value.offset??''}
      oninput={e=>set({...value,offset:e.currentTarget.value===''?null:e.currentTarget.valueAsNumber})}/>
  {:else}
    <input type="number" aria-label={'Число · '+label} value={value??''} oninput={e=>set(e.currentTarget.value===''?null:e.currentTarget.valueAsNumber)}/>
  {/if}
  <small>байт</small>
</div>
