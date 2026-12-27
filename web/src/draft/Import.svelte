<script lang="ts">
  import {type Ref,type Draft,type Report,type Upload,encode,unique} from './model'
  import type {Strategy} from '../monitoring/contract'
  let {draft,ref=$bindable(),copies,check,existing,ready=$bindable(),upload=$bindable()}:{
    draft:Draft;ref:Ref;copies:Strategy[];check:(d:Draft)=>Promise<Report>;existing:boolean;ready:boolean;upload:Upload|undefined
  }=$props()
  let mode=$state(0), id=$state(''), text=$state(''), error=$state(''), pending=$state(false)
  let file=$state<File>(), preview=$state<Strategy>(), data=$state('')
  let version=0
  import {onMount} from 'svelte'
  onMount(()=>{mode=existing?2:0;id=unique('copy',copies)})
  const copy=$derived(mode===2?copies.find(c=>c.id===ref.copy_id):preview)
  function clear(){
    version++;preview=undefined;pending=false;error='';data='';ref.copy_id='';ref.group=0
  }
  $effect(()=>{
    ready=copy?.parse==='recognized' && copy.groups.some(g=>g.number===ref.group)
    upload=mode!==2 && preview?.parse==='recognized'?{id:preview.id,data}:undefined
  })
  async function inspect(){
    clear()
    const v=version
    pending=true
    try{
      if(copies.some(c=>c.id===id))throw Error('Этот ID копии уже занят')
      if(!/^[A-Za-z0-9_-]{1,48}$/.test(id))throw Error('Проверьте ID копии')
      if(mode===0&&!file)throw Error('Выберите файл .args')
      if(mode===0 && file!.size>131072 || mode===1 && text.length>131072)throw Error('Предел 128 КиБ')
      const bytes=mode===0?new Uint8Array(await file!.arrayBuffer()):new TextEncoder().encode(text)
      if(v!==version)return
      data=encode(bytes)
      const result=await check({...draft,copies:[...draft.copies,{id,data}]})
      if(v!==version)return
      preview=result.copies.copies.find(c=>c.id===id)
      ref.copy_id=id
    }catch(e){if(v===version)error=(e as Error).message}
    finally{if(v===version)pending=false}
  }
</script>
<div class="seg">
  {#each ['Файл .args','Вставить текст','Из копии'] as title,i}
    <button type="button" aria-pressed={mode===i} onclick={()=>{if(mode!==i){clear();mode=i;file=undefined;text=''}}}>{title}</button>
  {/each}
</div>
{#if mode===2}
  <label>Доступная копия<select bind:value={ref.copy_id} onchange={()=>ref.group=0}>
    <option value="">Выберите копию</option>
    {#each copies as c}<option value={c.id}>{c.id} · {c.parse}</option>{/each}
  </select></label>
{:else}
  <label>ID копии<input required maxlength="48" bind:value={id} oninput={clear}/></label>
  {#if mode===0}
    <label>Файл .args<input type="file" accept=".args" onchange={e=>{clear();file=e.currentTarget.files?.[0]}}/></label>
  {:else}
    <label>Содержимое .args<textarea rows="5" spellcheck="false" autocomplete="off" placeholder="--filter-tcp=443" bind:value={text} oninput={clear}></textarea></label>
  {/if}
  <small>UTF-8 · до 128 КиБ · до 32 групп. Только локальный разбор, без запуска. Не вставляйте секреты.</small>
  <button type="button" class="minor" disabled={pending} onclick={inspect}>{pending?'Проверяем…':'Проверить копию'}</button>
{/if}
{#if error}<p role="alert">{error}</p>{/if}
{#if copy}
  <p><b>{copy.parse}</b> · {copy.id}</p>
  {#if copy.parse!=='recognized'}
    <p role="alert">{copy.parse==='partial'?'Часть параметров не распознана. Назначение запрещено.':'Не удалось разобрать группы. Проверьте фильтры и количество групп.'}</p>
  {/if}
  {#each copy.groups as g}
    <label class="check box"><input type="radio" name="group" disabled={copy.parse!=='recognized'} value={g.number} bind:group={ref.group}/>
      Группа {g.number} · {g.filters.map(f=>`${f.protocol}/${f.port??'?'}`).join(', ')} · hostlist: {g.hostlist?'есть':'нет'}
    </label>
  {/each}
{/if}
