import type { Registry, Strategy } from '../monitoring/contract.ts'

export type Domain = string | {exact:string} | {suffix:string}
export type Target = { domains?: Domain[]; networks?: string[]; domain_list_ids?:string[]; ip_list_ids?:string[] }
export type Component = Target & {id:string; selectors?:Target[]}
export type Service = {id:string;name:string;components:Component[]}
export type Ref = {id:string;copy_id:string;group:number}
export type Rule = {id:string;service_id:string;component_id:string;strategy_id:string;priority:number;enabled:boolean;
  filter:{transport:string;port:number;protocol?:string};exclude?:Target}
export type Catalog = {services:Service[];bindings:Rule[];strategies:Ref[];
  domain_lists:{id:string;domains:Domain[]}[];ip_lists:{id:string;networks:string[]}[]}
export type Upload = {id:string;data:string}
export type Draft = {catalog:Catalog;copies:Upload[]}
export type Kind = keyof Catalog | 'components' | 'copies'
export type Item = {kind:Kind;id:string;service?:string}
export type Report = {copies:Registry;project:{status:string;profiles:{
  binding_id:string;warning:string|null;checks:Record<string,{status:string;reason:string}>}[]}
  diff:{changes:{binding_id:string;fields:string[]}[];evaluation_order?:{transport:string;port:number;priority:number;before:string[];after:string[]}[]}
  explanation?:{outcome:{decision:string;binding_id:string|null;reason:string};trace:{binding_id:string;reason:string;result:string}[]}}
export const names = {services:'Сервис', components:'Компонент',bindings:'Правило', strategies:'Стратегия',
  domain_lists:'Список доменов',ip_lists:'Список IP',copies:'Копия'}
export function diagnostic(message:string){
  const hints:Record<string,string>={
    'invalid target: empty domain condition':'Укажите домен или список. Для поиска только по IP снимите условие домена.',
    'invalid target: empty IP condition':'Укажите адрес или список. Для поиска только по имени снимите условие IP.',
    'invalid target: empty selector':'Задайте хотя бы одну цель в каждом варианте.',
    'invalid target: empty or duplicate':'Проверьте уникальность ID и заполните список.',
    'invalid target: host bits':'Проверьте адрес сети. Подсказка Rust:',
    'invalid target: invalid domain':'Проверьте доменное имя. Нужны как минимум две метки без схемы и пути.',
    'invalid target: invalid IP':'Проверьте IP и длину префикса. Сеть /0 запрещена.',
    'invalid catalog':'Проверьте ID, обязательные поля и числовые значения.',
    'invalid binding':'Проверьте уникальность ID правила, транспорт и порт выбранной группы.',
    'invalid strategy':'Проверьте ID стратегии, копию и номер группы.',
    'invalid or duplicate service':'Проверьте название и уникальность ID сервиса или компонента.',
    'invalid synthetic':'Проверьте JSON запроса, протокол и ожидаемые поля.',
    'equal-priority conflict':'Разные стратегии пересекаются. Измените условия или приоритет.',
    'catalog or resolved':'Превышен предел размера или сложности. Сократите каталог или запрос.',
  }
  const prefix=Object.keys(hints).find(k=>message.startsWith(k))
  return prefix?`${hints[prefix]} ${message}`:message
}
export const same = (a:Item,b:Item)=>a.kind===b.kind && a.id===b.id && a.service===b.service
export const key=(x:Item)=>`${names[x.kind]} · ${x.service?x.service+'/':''}${x.id}`
export function arms(c:Component):Target[]{return c.selectors??[c]}
export function component(c:Catalog,r:Rule){
  return c.services.find(s=>s.id===r.service_id)!.components.find(x=>x.id===r.component_id)!
}
export function compatible(ref:Ref,rule:Rule,copies:Strategy[]){
  const copy=copies.find(x=>x.id===ref.copy_id)
  return copy?.parse==='recognized' && !!copy.groups.find(g=>g.number===ref.group)?.filters.some(
    f=>f.protocol.toLowerCase()===rule.filter.transport && f.port===rule.filter.port)
}
export const domainName=(x:Domain)=>typeof x==='string'?x:'exact' in x?x.exact:x.suffix
export const isExact=(x:Domain)=>typeof x!=='string' && 'exact' in x
export function summary(t:Target,mode:'selector'|'exclude'='selector'){
  const d=[...(t.domains??[]).map(x=>(isExact(x)?'=':'')+domainName(x)),...(t.domain_list_ids??[]).map(x=>'@'+x)]
  const n=[...t.networks??[],...(t.ip_list_ids??[]).map(x=>'@'+x)]
  return [d.join(', '),n.join(', ')].filter(Boolean).join(mode==='exclude'?' ИЛИ ':' И ')
}
export function uses(c:Catalog,item:Item):Item[]{
  const result:Item[]=[]
  const {id,kind,service}=item
  const listed=(t?:Target)=>kind==='domain_lists'?t?.domain_list_ids?.includes(id):kind==='ip_lists'&&t?.ip_list_ids?.includes(id)
  for(const s of c.services)for(const x of s.components)if(arms(x).some(listed))result.push({kind:'components',service:s.id,id:x.id})
  for(const r of c.bindings){
    if((kind==='services'&&r.service_id===id)||(kind==='components'&&r.service_id===service&&r.component_id===id)||
      (kind==='strategies'&&r.strategy_id===id)||listed(r.exclude))result.push({kind:'bindings',id:r.id})
  }
  if(kind==='copies')for(const x of c.strategies)if(x.copy_id===id)result.push({kind:'strategies',id:x.id})
  return result
}
export function affected(c:Catalog,item:Item){
  const deps=uses(c,item)
  return c.bindings.filter(r=>deps.some(x=>x.kind==='bindings'?x.id===r.id:
    x.kind==='components'&&x.service===r.service_id&&x.id===r.component_id))
}
export function replacements(c:Catalog,id:string,copies:Strategy[]){
  return c.strategies.filter(s=>s.id!==id && c.bindings.every(r=>r.strategy_id!==id||compatible(s,r,copies)))
}
export function remove(d:Draft,item:Item,copies:Strategy[],replacement=''){
  const c=d.catalog
  const {kind,id,service}=item
  if(uses(c,item).length){
    if(kind!=='strategies'||!replacements(c,id,copies).some(x=>x.id===replacement))throw Error('Сначала снимите зависимости')
    for(const r of c.bindings)if(r.strategy_id===id)r.strategy_id=replacement
  }
  const rows=kind==='copies'?d.copies:kind==='components'?c.services.find(s=>s.id===service)!.components:c[kind]
  if(kind==='components'&&rows.length===1)throw Error('Подтвердите удаление сервиса отдельно')
  const index=rows.findIndex(x=>x.id===id)
  if(index<0)throw Error('Объект не найден')
  rows.splice(index,1)
}
export function declarations(base:Draft,current:Draft){
  function entries(d:Draft){
    const m=new Map<string,string>()
    for(const {components,...s} of d.catalog.services){
      m.set(key({kind:'services',id:s.id}),JSON.stringify(s))
      for(const x of components)m.set(key({kind:'components',service:s.id,id:x.id}),JSON.stringify(x))
    }
    for(const kind of ['bindings','domain_lists','ip_lists','strategies','copies'] as const)
      for(const row of kind==='copies'?d.copies:d.catalog[kind])m.set(key({kind,id:row.id}),kind==='copies'?'':JSON.stringify(row))
    return m
  }
  const a=entries(base),b=entries(current),changes:string[]=[]
  for(const k of new Set([...a.keys(),...b.keys()])){
    if(a.get(k)===b.get(k))continue
    const prior=a.get(k),next=b.get(k)
    let action=!a.has(k)?'Добавлено':!b.has(k)?'Удалено':'Изменено'
    if(prior&&next&&k.startsWith('Правило ·')&&JSON.parse(prior).enabled!==JSON.parse(next).enabled)
      action=JSON.parse(next).enabled?'Включено':'Выключено'
    changes.push(`${action}: ${k}`)
  }
  const ids=(x:Draft,y:Draft)=>x.catalog.bindings.filter(r=>y.catalog.bindings.some(v=>v.id===r.id)).map(r=>r.id).join(', ')
  if(ids(base,current)!==ids(current,base))changes.push('Изменён порядок правил')
  return changes
}
export function encode(bytes:Uint8Array){
  if(bytes.length>131072)throw Error('Предел 128 КиБ')
  let raw=''
  for(let i=0;i<bytes.length;i+=8192)raw+=String.fromCharCode(...bytes.subarray(i,i+8192))
  return btoa(raw)
}
export function unique(prefix:string,rows:{id:string}[]){
  let i=1
  while(rows.some(r=>r.id===`${prefix}-${i}`))i++
  return `${prefix}-${i}`
}
