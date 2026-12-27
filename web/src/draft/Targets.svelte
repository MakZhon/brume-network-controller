<script lang="ts">
  import {type Target,type Catalog,isExact,domainName} from './model'
  let {t=$bindable(),catalog,only,invalidate}:{t:Target;catalog:Catalog;only?:'domain_lists'|'ip_lists';invalidate?:()=>void}=$props()
  const lines=(s:string)=>s.split('\n').map(x=>x.trim()).filter(Boolean)
  let exact=$state(false)
  function setDomain(value:string,mode:boolean){
    t.domains=[...(t.domains??[]).filter(x=>isExact(x)!==mode),...lines(value).map(x=>mode?{exact:x}:x)]
  }
</script>

{#if only!=='ip_lists'}
  {#if only || t.domains || t.domain_list_ids}
    <div class="box">
      <div class="strip"><b>Домены</b>
        {#if !only}<button type="button" class="danger" onclick={()=>{invalidate?.();delete t.domains;delete t.domain_list_ids}}>Снять условие домена</button>{/if}
      </div>
      {#if !only}
        {#each catalog.domain_lists as list}
          <label class="check"><input type="checkbox" checked={t.domain_list_ids?.includes(list.id)} onchange={e=>{
            const ids=t.domain_list_ids??[]
            t.domain_list_ids=e.currentTarget.checked?[...ids,list.id]:ids.filter(id=>id!==list.id)
          }}/>@{list.id}</label>
        {/each}
      {/if}
      <div class="seg">
        {#each [false,true] as mode}
          <button type="button" aria-pressed={exact===mode} onclick={()=>exact=mode}>{mode?'Только это имя':'Включая поддомены'} ({(t.domains??[]).filter(x=>isExact(x)===mode).length})</button>
        {/each}
      </div>
      {#key exact}
        <label>{exact?'Точные имена':'Домены и поддомены'} · по одному в строке
          <textarea rows="3" placeholder="media.example" value={(t.domains??[]).filter(x=>isExact(x)===exact).map(domainName).join('\n')} onchange={e=>setDomain(e.currentTarget.value,exact)}></textarea>
        </label>
      {/key}
    </div>
  {:else}
    <button class="minor" type="button" onclick={()=>{invalidate?.();t.domains=[]}}>+ Домены</button>
  {/if}
{/if}
{#if only!=='domain_lists'}
  {#if only || t.networks || t.ip_list_ids}
    <div class="box">
      <div class="strip"><b>IP и сети</b>
        {#if !only}<button type="button" class="danger" onclick={()=>{invalidate?.();delete t.networks;delete t.ip_list_ids}}>Снять условие IP</button>{/if}
      </div>
      {#if !only}
        {#each catalog.ip_lists as list}
          <label class="check"><input type="checkbox" checked={t.ip_list_ids?.includes(list.id)} onchange={e=>{
            const ids=t.ip_list_ids??[]
            t.ip_list_ids=e.currentTarget.checked?[...ids,list.id]:ids.filter(id=>id!==list.id)
          }}/>@{list.id}</label>
        {/each}
      {/if}
      <label>IPv4, IPv6 или CIDR · по одному в строке
        <textarea rows="3" placeholder="192.0.2.16/28" value={t.networks?.join('\n')??''} onchange={e=>t.networks=lines(e.currentTarget.value)}></textarea>
      </label>
    </div>
  {:else}
    <button class="minor" type="button" onclick={()=>{invalidate?.();t.networks=[]}}>+ IP / CIDR</button>
  {/if}
{/if}
