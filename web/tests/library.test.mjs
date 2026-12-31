import test from 'node:test'
import assert from 'node:assert/strict'
import {bindings,ambiguousNames,displayStrategyId,key,pair,available,brokenLink,contextFor,draftOf,bytes,makeStep,initial,display} from '../src/library/model.ts'
import {client,pages,queue,Problem} from '../src/library/client.ts'

test('copy retains step IDs, duplicates, missing fields and explicit false, never server fields',()=>{
  const step={id:'a',method:'x',arguments:[{key:'pos',value:[-1,{marker:'host',offset:3},-1]},{key:'optional',value:false}]}
  const data={name:'Вариант',transport:'tcp',event:'data',steps:[step]}
  const draft=draftOf({...data,id:'old',revision:2})
  assert.deepEqual(draft,data)
  draft.steps[0].arguments.reverse()
  assert.equal(step.arguments[1].value,false)
  assert.equal(bytes('яя'),4)
  assert.equal(display(step.arguments[0].value),'-1, host+3, -1')
  assert.equal(initial({field:'integer'}),null)
})

test('extra method, empty event restriction and explicit rule context',()=>{
  const method={id:'future',parameters:[{key:'mode',field:{choice:['a','b']},required:true}],events:[],transports:['tcp']}
  assert.ok(available(method,{transport:'tcp',event:'syn'}))
  assert.ok(!available(method,{transport:'udp',event:'data'}))
  assert.equal(contextFor(undefined,{filter:{transport:'tcp',port:443}}).event,'data')
  assert.equal(contextFor(undefined,{filter:{transport:'tcp',protocol:'tls'}}).event,'client_hello')
  assert.deepEqual(makeStep(method,'stable'),{method:'future',id:'stable',arguments:[{key:'mode',value:'a'}]})
})

test('resource identity does not silently become external',()=>{
  const c={methods:[{id:'first',parameters:[{key:'out',field:'output_resource'}]},{id:'use',parameters:[]}]}
  const a={id:'a',method:'first',arguments:[{key:'out',value:'name'}]}
  const b={id:'b',method:'use',arguments:[{key:'in',value:'name'}],inputs:[{key:'in',source:'step',step_id:'a'}]}
  assert.equal(brokenLink([a,b],c,1),'')
  assert.match(brokenLink([b,a],c,0),/раньше/)
  assert.match(brokenLink([b],c,0),/удалён/)
  a.arguments[0].value='changed'
  assert.match(brokenLink([a,b],c,1),/переименован/)
  assert.equal(b.inputs[0].source,'step')
})

test('rule joins by component pair and binding, selectors and exceptions retain operators',()=>{
  const state={catalog:{services:[{id:'b',name:'B',components:[{id:'web',selectors:[
    {domains:[{exact:'demo.test'}],networks:['192.0.2.1']},{domains:['example.com']}]}]}],
    bindings:[{id:'rule',component_id:'web',service_id:'b',filter:{transport:'tcp',port:443},
      exclude:{domains:['except.test'],networks:['192.0.2.2']}}]},
    component_names:['a','b'].map(id=>({service_id:id,component_id:'web',name:id})),
    rules:[{binding_id:'rule',assignment:{revision:1}}]}
  const [r]=bindings(state)
  assert.equal(r.component,'b')
  assert.equal(r.assignment.revision,1)
  assert.match(r.condition,/точно .* И .* ИЛИ .*суффикс .*Кроме: .* ИЛИ /)
})

test('pagination deduplicates and concurrency is bounded',async()=>{
  const items=await pages(async n=>({items:[{strategy_id:'s'},{strategy_id:String(n)}],next_offset:n===0?50:null}))
  assert.equal(items.length,3)
  await assert.rejects(pages(async()=>({items:[],next_offset:0})))
  const run=queue(3)
  let peak=0,count=0
  await Promise.all(Array.from({length:80},()=>run(async()=>{
    peak=Math.max(peak,++count);await Promise.resolve();count--
  })))
  assert.equal(peak,3)
})

test('library client uses loopback, no redirects, cache or automatic write retries',async()=>{
  globalThis.location={hostname:'127.0.0.1'}
  let calls=0,expired=false
  const api=client('a'.repeat(64),()=>expired=true)
  globalThis.fetch=async (url,o)=>{
    calls++
    assert.equal(o.redirect,'error');assert.equal(o.credentials,'omit');assert.equal(o.cache,'no-store')
    assert.equal(o.mode,'same-origin');assert.equal(o.headers['Content-Type'],'application/json')
    if(url.endsWith('/create'))throw Error('lost')
    return Response.json({code:'unauthorized',message:'Войдите снова'},{status:401})
  }
  await assert.rejects(api.request('create',{strategy:{}}),/lost/)
  await assert.rejects(api.request('state'),Problem)
  assert.ok(expired)
  location.hostname='example.invalid'
  await assert.rejects(api.request('methods'))
  assert.equal(calls,2)
  api.close()
})

test('only different identities make a name ambiguous across assignments and revisions',()=>{
  const a={strategy_id:'one',revision:1,name:'Мой вариант'}
  const latest={...a,revision:2,name:'Переименована'}
  const b={...a,strategy_id:'two'}
  assert.deepEqual([...ambiguousNames([null,a,latest,{...a,revision:3},undefined])],[])
  assert.deepEqual([...ambiguousNames([latest,b,a])],['Мой вариант'])
})

test('only rules with identical labels need binding IDs, independent of order',()=>{
  const entries=['video','off','other'].map((id,i)=>({id,service_id:'s',component_id:'v',enabled:i!==1,
    filter:{transport:'tcp',port:i===2?80:443}}))
  const state={catalog:{services:[{id:'s',name:'Site',components:[{id:'v',selectors:[{domains:['example.com']}]}]}],
    bindings:entries},component_names:[{service_id:'s',component_id:'v',name:'Видео'}],
    rules:entries.map(r=>({binding_id:r.id,assignment:null}))}
  const labels=['Site · Видео · TCP 443 · video','Site · Видео · TCP 443 · off','Site · Видео · TCP 80']
  assert.deepEqual(bindings(state).map(r=>r.label),labels)
  entries.reverse()
  assert.deepEqual(bindings(state).map(r=>r.label),labels.reverse())
})

test('manual strategy labels keep the assigned ID and revision intact',()=>{
  const assignment={strategy_id:'user-27',revision:2,name:'Мой вариант'}
  assert.equal(displayStrategyId(assignment.strategy_id),'manual-strategy-27')
  assert.equal(displayStrategyId('user-1'),'manual-strategy-1')
  assert.equal(displayStrategyId('user-9007199254740993'),'manual-strategy-9007199254740993')
  assert.equal(key(assignment),'user-27:2')
  assert.deepEqual(pair(assignment),{strategy_id:'user-27',revision:2})
  for(const id of ['split','user-example','user-12-copy','x-user-1','manual-strategy-1','user-01'])
    assert.equal(displayStrategyId(id),id)
})
