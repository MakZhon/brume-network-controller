import { arms, domainName, isExact, type Catalog, type Rule, type Target } from '../draft/model.ts'

export const events = {
  client_hello:'TLS ClientHello', http_request:'HTTP-запрос', data:'Данные',
  syn:'SYN', syn_ack:'SYN + ACK', dht:'DHT'
}
export type EventName = keyof typeof events
export type Transport = 'tcp'|'udp'
export type Context = { transport:Transport; event:EventName }
export const choices:Record<Transport,EventName[]> = {
  tcp:['client_hello','http_request','data','syn','syn_ack'], udp:['data','dht']
}
export const contextName = (s:Context) => `${s.transport.toUpperCase()} · ${events[s.event]}`
type Bounds = {min:number;max:number}
export type Spec = {
  range?:Bounds; unsigned?:Bounds; aligned?:Bounds & {multiple_of:number}
  bytes?:number; interface?:{min_bytes:number;max_bytes:number}
  choice?:string[]; choices?:string[]; positions?:Bounds
  auto_ttl?:Record<string,[number,number]>
  payload?:Record<Transport,string[]> & {events:[EventName,string|null][]}
  cutoff?:Bounds & {modes:{mode:string;name:string}[]}
  tls_mod?:{kind:string;requires_hostname:boolean}[]
  urgent_pointer?:{numeric:Bounds;boundaries:Record<string,string>;position:{offset:Bounds}}
  unsupported?:string
}
export type Param = {
  key:string; name:string; description?:string; field:string|Spec; required:boolean
  transports?:Transport[]; ip_version?:string
  dependency?:'none'|{exclusive?:string;requires_true?:string;disjoint?:string;requires_choice?:{key:string;value:string}}
}
export type Group = { id:string; name:string; parameters:Param[] }
export type Method = Group & {
  description:string; category:string; transports:Transport[]; events:EventName[]
  groups:string[]; illustration:string
}
export type Methods = {
  methods:Method[]; group_catalog:{groups:Group[]}
  position_catalog:{markers:{id:string;name:string;description:string;contexts:EventName[]}[]}
}
export type Marker = {marker:string;offset:number|null}
export type Position = number|Marker|null
export type Argument = {key:string;value:unknown}
export type Link = {key:string;source:'external'|'step';step_id?:string}
export type Step = {
  method:string; id:string; arguments:Argument[]
  group_arguments?:{group:string;arguments:Argument[]}[]; inputs?:Link[]
}
export type Draft = Context & {name:string;description?:string;steps:Step[]}
export type Pair = {strategy_id:string;revision:number}
export type Summary = Pair & Context & {
  name:string; source:'user'|'builtin'; references:number;total_references:number;created_at:number
}
export type Usage = {binding_id:string;revision:number;enabled:boolean}
export type Detail = {
  strategy:Draft & {id:string;revision:number}; usage:Usage[]
  resources:{source:string;name:string;producer:{step_id:string;key:string}|null;consumers:{step_id:string;key:string}[]}[]
}
export type Assignment = Pair & {name:string;status:'compatible'|'incompatible'|'needs_review';reason:string}
export type State = {
  catalog_generation:number; catalog:Catalog
  component_names:{service_id:string;component_id:string;name:string}[]
  rules:{binding_id:string;assignment:Assignment|null}[]
}
export type Binding = Rule & {service:string;component:string;label:string;condition:string;assignment:Assignment|null}
// Only for visible strategy labels. The API and selection keys use the original ID.
export function displayStrategyId(id:string):string {
  return id.replace(/^user-([1-9][0-9]*)$/, 'manual-strategy-$1')
}
export const key = (p:Pair) => `${p.strategy_id}:${p.revision}`
export const pair = (p:Pair):Pair => ({strategy_id:p.strategy_id,revision:p.revision})
export const bytes = (s:string) => new TextEncoder().encode(s).length
export const reason:Record<string,string> = {
  transport_mismatch:'Транспорт стратегии отличается от транспорта правила.',
  protocol_mismatch:'Событие не соответствует протоколу правила.',
  no_applicable_step:'Ни один шаг не подходит для указанного протокола. Проверьте фильтры данных и маркеры.',
  protocol_match:'Событие соответствует протоколу.',
  protocol_unspecified:'Протокол в правиле не указан. По номеру порта нельзя определить тип сообщения.',
  event_uncertain:'Правило не гарантирует нужное событие. Проверьте условия шагов.'
}
// A pinned revision can have a different name from its latest revision.
export function ambiguousNames(entries:(Pick<Assignment,'name'|'strategy_id'>|null|undefined)[]) {
  const owners=new Map<string,string>(),duplicates=new Set<string>()
  for(const item of entries){
    if(!item)continue
    const previous=owners.get(item.name)
    if(previous!==undefined&&previous!==item.strategy_id)duplicates.add(item.name)
    owners.set(item.name,item.strategy_id)
  }
  return duplicates
}
export function bindings(s:State):Binding[] {
  const c=s.catalog
  function describe(t:Target, exclude=false) {
    const domains=[...t.domains??[],...(t.domain_list_ids??[]).flatMap(id=>c.domain_lists.find(d=>d.id===id)?.domains??[])]
    const nets=[...t.networks??[],...(t.ip_list_ids??[]).flatMap(id=>c.ip_lists.find(d=>d.id===id)?.networks??[])]
    return [domains.map(d=>(isExact(d)?'точно ':'суффикс ')+domainName(d)).join(' ИЛИ '),nets.join(' ИЛИ ')]
      .filter(Boolean).map(v=>`(${v})`).join(exclude?' ИЛИ ':' И ')
  }
  const rows=c.bindings.map(r=>{
    const service=c.services.find(x=>x.id===r.service_id)!
    const comp=service.components.find(x=>x.id===r.component_id)!
    const component=s.component_names.find(x=>x.service_id===service.id&&x.component_id===comp.id)!.name
    const f=r.filter as Rule['filter'] & {ports?:Array<string|number>}
    const label=`${service.name} · ${component} · ${f.transport.toUpperCase()} ${f.port??f.ports?.join(', ')}${f.protocol?' · '+f.protocol.toUpperCase():''}`
    return {...r,service:service.name,component,label,
      condition:arms(comp).map(x=>describe(x)).join(' ИЛИ ')+(r.exclude?' · Кроме: '+describe(r.exclude,true):''),
      assignment:s.rules.find(x=>x.binding_id===r.id)!.assignment}
  })
  const labels=new Set<string>(),duplicates=new Set<string>()
  for(const {label} of rows){
    if(labels.has(label))duplicates.add(label)
    labels.add(label)
  }
  return rows.map(r=>duplicates.has(r.label)?{...r,label:r.label+' · '+r.id}:r)
}
export function draftOf({id,revision,...draft}:Detail['strategy']):Draft {
  return JSON.parse(JSON.stringify(draft))
}
export const available = (m:Method,c:Context) =>
  m.transports.includes(c.transport) && (!m.events.length||m.events.includes(c.event))
export function contextFor(m?:Method,r?:Binding):Context {
  const transport=(r?.filter.transport??m?.transports[0]??'tcp') as Transport
  const protocol=r?.filter.protocol
  const event=r ? protocol==='tls'?'client_hello':protocol==='http'?'http_request':'data'
    : choices[transport].find(event=>!m||available(m,{transport,event}))??'data'
  return {transport,event}
}
export const kind = (p:Param) => typeof p.field==='string'?p.field:Object.keys(p.field)[0]
export const spec = (p:Param):Spec => typeof p.field==='string'?{}:p.field
export const supported = (p:Param) => ['range','unsigned','integer','aligned','bytes','interface','hostname','choice',
  'choices','flag','auto_ttl','payload','positions','position','cutoff','tls_mod','urgent_pointer','resource','output_resource'].includes(kind(p))
export const marker = (name='host',offset=1):Marker => ({marker:name,offset})
export function initial(p:Param):unknown {
  const f=spec(p)
  switch(kind(p)){
    case 'choice':return f.choice![0]
    case 'choices': case 'payload': case 'tls_mod':return []
    case 'positions':return Array.from({length:f.positions!.min},(_,i)=>marker(i?'endhost':'host',f.positions!.min===1?1:0))
    case 'position':return marker()
    case 'urgent_pointer':return 'b'
    case 'flag':return false
    case 'auto_ttl':return {delta:-1,min:1,max:255}
    case 'cutoff':return {mode:f.cutoff!.modes[0].mode,value:0}
    case 'bytes':case 'resource':case 'output_resource':case 'hostname':case 'interface':return ''
    default:return null
  }
}
export function makeStep(m:Method,id:string):Step {
  const step:Step={id,method:m.id,arguments:[]}
  const examples:Record<string,Record<string,unknown>>={
    multisplit:{pos:[marker()]},wsize:{wsize:4096},wssize:{wsize:4096},wssize_fixer:{wsize:4096},
    udplen:{increment:16},http_hostcase:{spell:'hOsT'},tls_client_hello_clone:{blob:'sample_copy'}
  }
  for(const p of m.parameters){
    const example=examples[m.id]?.[p.key]
    if(p.required||example!==undefined){
      step.arguments.push({key:p.key,value:example??initial(p)})
      if(kind(p)==='resource') (step.inputs??=[]).push({key:p.key,source:'external'})
    }
  }
  return step
}
export function outputs(steps:Step[],catalog:Methods){
  return steps.flatMap((s,i)=>s.arguments.filter(a=>catalog.methods.find(m=>m.id===s.method)?.parameters
    .some(p=>p.key===a.key&&kind(p)==='output_resource')).map(a=>({step:s.id,n:i+1,name:String(a.value)})))
}
export function brokenLink(steps:Step[],catalog:Methods,index:number){
  const s=steps[index]
  for(const link of s.inputs??[]){
    if(link.source!=='step')continue
    const producer=outputs(steps,catalog).find(o=>o.step===link.step_id)
    if(!producer)return 'Источник удалён. Выберите другой источник шаблона.'
    if(producer.n>index)return `Источник в шаге ${producer.n} должен быть раньше. Переместите его выше.`
    if(producer.name!==s.arguments.find(a=>a.key===link.key)?.value)
      return `Результат шага ${producer.n} переименован. Выберите источник заново.`
  }
  return ''
}
export function display(v:unknown):string {
  if(v==null)return '…'
  if(Array.isArray(v))return v.map(display).join(', ')
  if(typeof v==='object'){
    if('marker' in v && 'offset' in v)return `${v.marker}${Number(v.offset)>=0?'+':''}${display(v.offset)}`
    return Object.entries(v).map(([k,x])=>`${k}: ${display(x)}`).join(' · ')
  }
  return typeof v==='boolean'?(v?'Да':'Нет'):String(v)
}
