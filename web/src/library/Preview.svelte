<script lang="ts">
  import {ArrowRight} from '@lucide/svelte'
  import {display, events, type Step,type Method,type Context,type Position} from './model.ts'
  let {step,method,context,steps,invalid=''}:{step:Step;method:Method;context:Context;steps:Step[];invalid?:string}=$props()
  const id=$derived(method.id)
  const v=$derived(Object.fromEntries(step.arguments.map(a=>[a.key,a.value])))
  const host='www.example.com'
  const points=$derived((Array.isArray(v.pos)?v.pos:['pos' in v?v.pos:v.midhost]).filter(x=>x!==undefined) as Position[])
  function boundary(p:Position){
    if(!p||typeof p==='number'||p.offset===null)return NaN
    const start:Record<string,number>={host:0,endhost:host.length,sld:4,endsld:11}
    return start[p.marker]+p.offset
  }
  const cuts=$derived(points.map(boundary))
  const size=$derived(id==='udplen'?160:8192)
  const after=$derived(id==='udplen'&&v.increment!=null?size+Number(v.increment):v.wsize)
  const skip=$derived(size<Number(v.min??0)||size>Number(v.max??65535)||Number(after)<1)
  const http=$derived(({http_domcase:['Host: www.example.com','Host: WwW.Example.com'],
    http_hostcase:['Host: www.example.com',`${v.spell??'Host'}: www.example.com`],
    http_methodeol:['GET /','↵ GET /'],http_unixeol:['CRLF','LF']} as Record<string,string[]>)[id])
  function source(key:string){
    const link=step.inputs?.find(l=>l.key===key)
    const index=steps.findIndex(s=>s.id===link?.step_id)
    return link?.source==='step'?(index<0?'Источник удалён':`Шаг ${index+1}`):'Внешний ресурс'
  }
</script>
<p>{method.description}</p>
<div class="diagram" data-preview>
  <div class="between wrap"><small>Учебный пример · {events[context.event]}</small><span class="tag lilac">{id}</span></div>
  {#if invalid}
    <p class="warning">{invalid}</p>
  {:else if id==='fake'||id==='tls_client_hello_clone'}
    <div class="viz">
      <span class="seg">Исходное сообщение</span>
      {#if id==='fake'}
        <span>+</span><span class="seg alt">Дополнительное<em>{source('blob')} · {display(v.blob)}</em></span>
      {:else}
        <ArrowRight/><span class="seg alt">Копия · {display(v.blob)}</span>
      {/if}
    </div>
    <div class="caption">{id==='fake'?'Доставка и наличие шаблона не подтверждены.':'Подготовка результата ClientHello без отправки.'}
      {#if v.fallback} Резерв: {source('fallback')} · {display(v.fallback)}{/if}</div>
  {:else if http}
    <div class="viz"><span class="seg">{http[0]}</span><ArrowRight/><span class="seg alt">{http[1]}</span></div>
    <div class="caption">{id==='http_domcase'?'Один из возможных вариантов':'Изменение HTTP · до и после'}</div>
  {:else if ['wsize','wssize','wssize_fixer','udplen'].includes(id)}
    {@const skipped=id==='udplen'&&skip}
    {@const result=skipped?size:after}
    <div class="space"><small>До · {size} байт</small><div class="bar" style:width={`${100*size/Math.max(size,Number(result)||0)}%`}></div>
    <small>После · {result==null?'значение не задано':`${result} байт`}</small>
    <div class="bar alt" style:width={`${100*Number(result||0)/Math.max(size,Number(result)||0)}%`}></div></div>
    <div class="caption">{id==='udplen'?(skipped?'Пропуск: длина вне границ или результат меньше 1 байта':'Длина учебной датаграммы'):
      `Поле окна TCP без масштабирования · ${id==='wsize'?'ответ SYN + ACK':id==='wssize'?'соединение':'коррекция'}`}</div>
  {:else if method.illustration==='segments'||points.length}
    {#if points.some(p=>p===null||typeof p==='object'&&p.offset===null)}
      <p class="warning">Заполните число или смещение, чтобы увидеть границу.</p>
    {:else if cuts.length && cuts.every(n=>Number.isInteger(n)&&n>=0&&n<=host.length)}
      {@const sorted=[...new Set([0,...cuts,host.length])].sort((a,b)=>a-b)}
      <div class="viz">
        {#each sorted.slice(1) as end,i}
          {@const range=id==='tcpseg'&&sorted[i]>=cuts[0]&&end<=cuts[1]}
          <span class="seg" class:alt={id==='tcpseg'?range:i%2===1}>{host.slice(sorted[i],end)}<em>{range?'Диапазон':`Часть ${i+1}`}</em></span>
        {/each}
      </div>
      <div class="caption">{id==='tcpseg'?'Диапазон':'Граница'} · {display(points)} · байты от начала имени: {cuts.join(', ')}</div>
    {:else}
      <div class="viz"><span class="seg">{host}</span></div>
      <div class="caption">{points.length?'Для точной границы нужны байты полного сообщения и положение имени в нём.':'Точка разделения не задана.'}</div>
    {/if}
    {#if v.seqovl!=null}<small>Перекрытие · {display(v.seqovl)} {method.parameters.some(p=>p.key==='seqovl'&&p.field==='position')?'от указанной позиции':'байт'}</small>{/if}
  {:else}
    <div class="viz"><span class="seg">{events[context.event]}</span><ArrowRight/><span class="seg alt">{method.name}</span></div>
    <div class="caption">{method.category} · {context.transport.toUpperCase()}</div>
  {/if}
</div>
{#if !invalid && (step.arguments.length||step.group_arguments?.length)}
  <div class="chips">
    {#each step.arguments as arg}
      <span>{method.parameters.find(p=>p.key===arg.key)?.name??arg.key} <b>{display(arg.value)}</b>
        {#if step.inputs?.some(i=>i.key===arg.key)} · {source(arg.key)}{/if}</span>
    {/each}
    {#each step.group_arguments??[] as g}
      {#each g.arguments as a}<span>{a.key} <b>{display(a.value)}</b></span>{/each}
    {/each}
  </div>
{/if}
