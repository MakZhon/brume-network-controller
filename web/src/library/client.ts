import type { Assignment, Detail, Draft, Methods, Pair, State, Summary, Usage } from './model.ts'

type Page = {items:Summary[];next_offset:number|null}
type Selection = {binding_id:string;expected_generation:number}
type Change = {changed:boolean;catalog_generation:number}
type Operations = {
  state:[undefined,State]; methods:[undefined,Methods]
  list:[{offset:number;limit:number},Page]
  history:[{strategy_id:string;offset:number;limit:number},Page]
  get:[Pair,Detail]
  validate:[{strategy:Draft},{valid:true}]
  create:[{strategy:Draft},Pair & {changed:boolean}]
  revise:[{strategy:Draft;strategy_id:string;expected_revision:number},Pair & {changed:boolean}]
  delete:[{strategy_id:string;expected_revision:number},{deleted:string}]
  assess:[Pair & Selection,{assignment:Assignment;catalog_generation:number}]
  assign:[Pair & Selection & {accept_needs_review?:true},Change]
  unassign:[Selection,Change]
}
export type Diagnostic = {code:string;message:string;step_id?:string;step_number?:number;path?:string;usage?:Usage[]}
export class Problem extends Error {
  data:Diagnostic
  constructor(data:Diagnostic){
    super(data.message)
    this.data=data
  }
}
export function message(e:unknown){
  if(!(e instanceof Problem))return 'Нет ответа. Проверьте соединение и перечитайте библиотеку.'
  const actions:Record<string,string>={
    stale:'Данные изменились в другой вкладке. Перечитайте библиотеку. Черновик можно сохранить отдельно.',
    unavailable:'Библиотека недоступна. Проверьте хранилище и повторите чтение. Управление стендом доступно отдельно.',
    busy:'Очередь занята. Повторите через несколько секунд.',
    quota:'Достигнут лимит библиотеки. Проверьте место и удалите ненужные свободные стратегии.',
    body_limit:'Сократите размер стратегии и повторите проверку.',
    not_found:'Запись не найдена. Перечитайте библиотеку.',
    needs_review:'Оцените выбор повторно и подтвердите предупреждение.',
    in_use:'Сначала снимите назначения во всех указанных правилах.'
  }
  return actions[e.data.code]??e.message
}
export function client(token:string,expired:()=>void){
  const controller=new AbortController()
  async function request<K extends keyof Operations>(op:K,body:Operations[K][0]):Promise<Operations[K][1]>{
    if(location.hostname!=='127.0.0.1'||!/^[a-f0-9]{64}$/.test(token))throw new Error('local only')
    const response=await fetch('/api/v1/management/library/'+op,{
      method:body?'POST':'GET',body:body?JSON.stringify(body):undefined,
      headers:{Authorization:`Bearer ${token}`,'Content-Type':'application/json'},
      mode:'same-origin',credentials:'omit',redirect:'error',cache:'no-store',
      signal:AbortSignal.any([controller.signal,AbortSignal.timeout(9000)])
    })
    if(response.status===401&&!controller.signal.aborted)expired()
    const data=await response.json()
    controller.signal.throwIfAborted()
    if(!response.ok)throw new Problem(data)
    return data
  }
  return {request,close:()=>controller.abort()}
}
export type Client=ReturnType<typeof client>

export async function pages(fetchPage:(offset:number)=>Promise<Page>,history=false){
  const items=new Map<string,Summary>()
  let offset=0
  for(;;){
    const page=await fetchPage(offset)
    for(const item of page.items)items.set(history?String(item.revision):item.strategy_id,item)
    if(page.next_offset===null)return [...items.values()]
    if(page.next_offset<=offset)throw new Error('pagination')
    offset=page.next_offset
  }
}

// One queue per session, including foreground reads of older revisions.
export function queue(limit:number){
  const waiting:(()=>void)[]=[]
  let active=0
  return async function run<T>(work:()=>Promise<T>):Promise<T>{
    if(active>=limit)await new Promise<void>(resume=>waiting.push(resume))
    else active++
    try{return await work()}finally{
      const next=waiting.shift()
      if(next)next()
      else active--
    }
  }
}
