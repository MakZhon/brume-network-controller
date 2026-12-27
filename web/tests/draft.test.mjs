import {test} from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {affected, declarations, encode, remove, replacements, summary, uses, unique} from '../src/draft/model.ts'
const demo=()=>({catalog:JSON.parse(readFileSync(new URL('../../docs/examples/m3f2/demo.json',import.meta.url))),copies:[]})
const copies=[{id:'demo',parse:'recognized',groups:['TCP','TCP','UDP','UDP'].map((protocol,i)=>({number:i+1,filters:[{protocol,port:i===3?55000:443}]}))}]

test('shared web strategy includes disabled rules, only compatible replacements are atomic',()=>{
  const d=demo(),c=d.catalog
  c.bindings[3].enabled=false
  const s={kind:'strategies',id:'web'}
  assert.deepEqual(uses(c,s).map(x=>x.id),['youtube-web','discord-web'])
  assert.deepEqual(replacements(c,'web',copies).map(x=>x.id),['video-tcp'])
  const before=structuredClone(d)
  assert.throws(()=>remove(d,s,copies,'video-udp'))
  assert.deepEqual(d,before)
  remove(d,s,copies,'video-tcp')
  assert.equal(c.bindings[0].strategy_id,'video-tcp')
  assert.equal(c.bindings[3].strategy_id,'video-tcp')
  assert.equal(c.bindings[3].enabled,false)
  assert.equal(c.strategies.length,3)
})
test('component dependencies respect service scope and last component requires explicit service deletion',()=>{
  const d=demo(),c=d.catalog
  const item={kind:'components',id:'web',service:'youtube'}
  assert.throws(()=>remove(d,item,copies))
  assert.throws(()=>remove(d,{kind:'services',id:'youtube'},copies))
  remove(d,{kind:'bindings',id:'youtube-web'},copies)
  remove(d,item,copies)
  assert.equal(c.services[1].components[0].id,'web')
  assert.equal(c.strategies.length,4)
  assert.equal(c.bindings[2].id,'discord-web')
  for(const id of ['youtube-video-tcp','youtube-video-quic'])remove(d,{kind:'bindings',id},copies)
  assert.throws(()=>remove(d,{...item,id:'video'},copies))
  remove(d,{kind:'services',id:'youtube'},copies)
  assert.equal(c.services.length,1)
})
test('list dependencies include OR and exclude-only references',()=>{
  const d=demo(),c=d.catalog
  const list={kind:'domain_lists',id:'youtube-video'}
  assert.deepEqual(affected(c,list).map(r=>r.id),['youtube-video-tcp','youtube-video-quic'])
  c.services[0].components[1]={id:'video',selectors:[{domains:['extra.test']},{domain_list_ids:[list.id]}]}
  assert.throws(()=>remove(d,list,copies))
  c.services[0].components[1].selectors.pop()
  c.bindings[3].exclude={domain_list_ids:[list.id]}
  assert.deepEqual(uses(c,list),[{kind:'bindings',id:'discord-web'}])
  assert.throws(()=>remove(d,list,copies))
  delete c.bindings[3].exclude
  remove(d,list,copies)
  assert.equal(c.domain_lists.length,1)
})
test('unused strategies and disabled rules remain visible in catalog changes',()=>{
  const a=demo(),b=demo()
  b.catalog.bindings[3].enabled=false
  assert.match(declarations(a,b)[0],/Выключено/)
  b.catalog.bindings.splice(3,1)
  b.catalog.strategies.push({id:'unused',copy_id:'extra',group:1})
  b.copies.push({id:'extra',data:'private'})
  assert.throws(()=>remove(b,{kind:'copies',id:'extra'},copies))
  const changes=declarations(a,b).join('\n')
  assert.match(changes,/Удалено: Правило · discord-web/)
  assert.match(changes,/unused/)
  assert.doesNotMatch(changes,/private/)
  remove(b,{kind:'strategies',id:'unused'},copies)
  remove(b,{kind:'copies',id:'extra'},copies)
  assert.equal(b.copies.length,0)
})
test('file and text share exact encoding and respect the byte limit',()=>{
  const data=readFileSync(new URL('../../docs/examples/m3f2/copies/demo.args',import.meta.url))
  assert.equal(encode(data),encode(new TextEncoder().encode(data.toString())))
  assert.equal(encode(new Uint8Array([255])),'/w==')
  assert.throws(()=>encode(new Uint8Array(131073)))
  assert.equal(unique('copy',[{id:'copy-1'}]),'copy-2')
})

test('domain and IP are conjunctive for selectors and alternatives for exclusions',()=>{
  const both={domains:[{exact:'a.test'},{suffix:'b.test'}],ip_list_ids:['voice-lab']}
  assert.equal(summary(both),'=a.test, b.test И @voice-lab')
  assert.equal(summary(both,'exclude'),'=a.test, b.test ИЛИ @voice-lab')
  assert.equal(summary({networks:['192.0.2.0/24']},'exclude'),'192.0.2.0/24')
  assert.equal(summary({domain_list_ids:['web']},'exclude'),'@web')
})
