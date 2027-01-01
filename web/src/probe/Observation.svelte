<script lang="ts">
  import {onDestroy} from 'svelte'
  import {Radar, LogOut} from '@lucide/svelte'
  import Probe from './Probe.svelte'
  import QualityBlock from './QualityBlock.svelte'
  import type {Quality,Report,Side} from './model'

  type Status={revision:number;phase:string;remaining_ms:number;quality:Quality;pending:boolean;error:string;slot:Side}
  type Cap={revision:number;interface:string;networks:string;fixture:boolean}
  const id=()=>crypto.randomUUID().replaceAll('-','')
  let tab=id(), epoch=0, timer:ReturnType<typeof setTimeout>,expiry:ReturnType<typeof setTimeout>
  let token=$state(''), password=$state(''), cap=$state<Cap>()
  let revision=0, busy=$state(false), transition=$state<string>(), notice=$state(''), address=$state(''), seconds=$state(60)
  let slot=$state<Side>('A'), status=$state.raw<Status>(), preview=$state.raw<Report>()
  let reports=$state.raw<Partial<Record<Side,Report>>>({}), retry=$state.raw<Record<string,unknown>>()
  const active=$derived(status&&['starting','running','stopping'].includes(status.phase))
  const phase:Record<string,string>={starting:'Запуск источника…',running:'Источник готов',stopping:'Остановка…',idle:'Нет записи',ready:'Запись завершена',failed:'Источник недоступен'}
  const failure:Record<string,string>={gateway:'Адрес шлюза недопустим.',filter:'Фильтр недоступен.',permission:'Недостаточно прав.',interface:'Интерфейс недоступен.',lost_source:'Источник потерян.',start_timeout:'Истекло время запуска.'}
  function reset(message=''){
    epoch++;clearTimeout(timer);clearTimeout(expiry)
    token=password=address='';status=cap=preview=retry=undefined;reports={};revision=0
    seconds=60;slot='A';tab=id();busy=false;transition=undefined;notice=message
  }
  async function post(op:string,data:object={},keepalive=false){
    if(location.hostname!=='127.0.0.1')throw Error()
    const r=await fetch('/api/v1/probe/'+op,{
      method:'POST',credentials:'omit',mode:'same-origin',redirect:'error',cache:'no-store',keepalive,
      headers:{Authorization:`Bearer ${token}`,'Content-Type':'application/json'},
      body:JSON.stringify({tab,...data}),signal:AbortSignal.timeout(5000)
    })
    if(!r.ok)throw r.status
    return r.json()
  }
  function leave(){
    if(cap&&(transition||status))void post('clear',{revision,transition},true).catch(()=>{})
    reset()
  }
  onDestroy(leave)
  function timeout(){
    clearTimeout(expiry)
    expiry=setTimeout(()=>{leave();notice='Доступ истёк.'},900000)
  }
  async function action(op:string,data:Record<string,unknown>={}){
    if(busy)return
    clearTimeout(timer)
    const version=epoch
    if(op==='start')transition=String(data.request)
    if(op==='decide')transition=data.save?'save':'discard'
    busy=true
    try{
      if(op==='capabilities')token=password.trim()
      const body=op==='capabilities'?{}:op==='clear'?{revision,transition}:{revision,...data}
      const response=await post(op,body).catch(error=>{
        if(op!=='decide'||version!==epoch||typeof error==='number')throw error
        return post(op,body)
      })
      if(version!==epoch)return
      notice='';retry=undefined;transition=undefined
      revision=response.revision
      if(op==='capabilities'){
        cap=response;password='';timeout();return
      }
      if(op==='clear'){
        reports={};preview=status=undefined;address='';slot='A';seconds=60
        if(response.phase==='stopping')notice='Источник завершает работу. Дождитесь освобождения перед новым запуском.'
        return
      }
      if(op==='decide'){
        if(data.save&&preview&&status)reports={...reports,[status.slot]:preview}
        preview=undefined
      }
      status=response
      timeout()
      if(response.pending){
        const r=await post('result',{revision,slot:response.slot,pending:true})
        if(version!==epoch)return
        if(r.dataset!==(cap?.fixture?'fixture':'live')||r.tested!==false)throw Error()
        preview=r
      }
    }catch(code){
      if(epoch!==version)return
      if(code===401||code===403||code===410){leave();notice='Доступ истёк или токен неверен.';return}
      if(op==='decide'){
        notice=`Нет подтверждения ${data.save?'сохранения':'отказа от записи'}. Наблюдение завершено. Нажмите «Проверить решение», чтобы безопасно повторить запрос.`
      }
      else if(code===422)notice='Укажите 1–4 разных точных адреса разрешённой сети и время 5–120 с.'
      else if(code===409)notice='Конфликт: запись занята другой вкладкой или запрос устарел.'
      else{
        notice='Нет подтверждения сервера. Наблюдение может продолжаться.'
        if(op==='start')retry=data
      }
    }finally{
      if(epoch===version){
        busy=false
        if(!retry&&(active||status?.pending&&!preview))timer=setTimeout(()=>action('status'),500)
      }
    }
  }
  function start(){
    const replace=!!reports[slot]
    if(replace&&!confirm(`Подготовить замену ${slot}? Старая запись останется до сохранения.`))return
    void action('start',{clients:address.trim().split(/[\s,]+/),seconds,slot,request:id(),replace})
  }
</script>
<svelte:window onpagehide={leave}/>
<main class="workspace observe">
  <div class="lib topbar">
    <strong class="row"><Radar/> BNC · Зондирование</strong>
    {#if cap}<button onclick={leave}><LogOut/>Выйти</button>{/if}
  </div>
  <div class="lib content probe stack">
    {#if notice}<div class="probe-warning" role="alert">{notice}</div>{/if}
    {#if !cap}
      <form class="probe-box stack" onsubmit={e=>{e.preventDefault();void action('capabilities')}}>
        <h1>Зондирование по IP</h1>
        <label>Временный токен<input type="password" autocomplete="off" bind:value={password} required/></label>
        <button class="primary" disabled={busy}>Войти</button>
      </form>
    {:else}
      <div class="between wrap">
        <h1>{cap.fixture?'Учебный источник':'Пассивное наблюдение'}</h1>
        <button disabled={busy||(!status&&!retry)} onclick={()=>action('clear')}>Очистить</button>
      </div>
      <div class="probe-box stack">
        <div><strong>{cap.interface} · {cap.networks}</strong>
          <p>Только выбранные IP на этом интерфейсе, включая фоновые приложения. В памяти до 15 минут бездействия: адреса, порты, видимые имена DNS и SNI, события и объёмы. Содержимое не сохраняется.</p>
        </div>
        <div class="row wrap capture">
          <label class="grow">IP клиентов через запятую<input bind:value={address} disabled={busy||!!active||!!preview||!!retry} placeholder="IPv4, IPv6" autocomplete="off"/></label>
          <label>Слот<select bind:value={slot} disabled={busy||!!active||!!preview||!!retry}><option>A</option><option>B</option></select></label>
          <label>Секунды<input type="number" min="5" max="120" bind:value={seconds} disabled={busy||!!active||!!preview||!!retry}/></label>
          {#if retry}<button disabled={busy} onclick={()=>action('start',retry)}>Повторить запуск</button>
          {:else if active}
            <button class="primary" disabled={busy||status?.phase==='stopping'} onclick={()=>action('stop',{discard:false})}>Остановить</button>
            <button disabled={busy} onclick={()=>action('stop',{discard:true})}>Отменить запись</button>
          {:else if !status?.pending}
            <button class="primary" disabled={busy||!address.trim()||!Number.isInteger(seconds)||seconds<5||seconds>120} onclick={start}>Начать</button>
          {/if}
        </div>
        {#if status}
          <strong role="status">{phase[status.phase]} {failure[status.error]??(status.error?'Проверьте источник.':'')}
            {#if status.phase==='running'} · осталось {Math.ceil(status.remaining_ms/1000)} с{/if}
          </strong>
          {#if active||preview}<QualityBlock q={status.quality} label={status.slot}/>{/if}
          {#if preview}
            <p>Окно {preview.window_ms} мс · Попыток: {preview.rows.length}. {preview.rows.length===0?'Нет наблюдений.':''} Короткое окно не подтверждает сбой.</p>
            <div class="row wrap">
              {#if transition==='save'||transition==='discard'}
              <button disabled={busy} onclick={()=>action('decide',{save:transition==='save'})}>Проверить решение</button>
              {:else}
              <button class="primary" disabled={busy} onclick={()=>action('decide',{save:true})}>{reports[status.slot]?'Заменить':'Сохранить в'} {status.slot}</button>
              <button disabled={busy} onclick={()=>action('decide',{save:false})}>Не сохранять</button>
              {/if}
            </div>
          {/if}
        {/if}
      </div>
    {/if}
  </div>
  {#if cap&&(reports.A||reports.B)}
    <Probe {token} expired={leave} live={reports}/>
  {/if}
</main>
<style>
  .workspace.observe{padding:0}
  .observe .content{padding-bottom:8px}
  form{max-width:460px;margin:8vh auto;width:100%}
  .capture{align-items:end}
  .capture label.grow{flex-basis:260px}
  .capture input[type=number]{width:95px;display:block}
  .capture label,.capture select{display:block}
  @media(max-width:600px){.capture label.grow{flex-basis:100%}}
</style>
