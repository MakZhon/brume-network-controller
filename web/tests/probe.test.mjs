import test from 'node:test'
import assert from 'node:assert/strict'
import {compare, endpoint, explanation, filter, stats, time} from '../src/probe/model.ts'

const attempt=(id,fields={},status='observed')=>({
  flow:{id,client:'2001:db8::1',remote:'2001:db8::2',transport:'tcp',client_port:50000+id,
    remote_port:443,domain:'api.example',goal:'tls',...fields},
  result:{status,goal_seen:status==='reset'||status==='observed'}
})

test('comparison preserves repeated attempts and ignores id, index, source port and ASCII case',()=>{
  const a=[attempt(1),attempt(2),attempt(3,{domain:null})]
  const b=[attempt(1,{domain:'other.example'}),attempt(7,{domain:'API.example'})]
  const groups=compare(a,b)
  assert.deepEqual(groups.map(g=>[g.A.map(r=>r.flow.id),g.B.map(r=>r.flow.id)]),[[[1,2],[7]],[[3],[]],[[],[1]]])
  for(const change of [{client:'2001:db8::7'},{remote:'2001:db8::7'},{transport:'udp'},{remote_port:8443},{goal:'connect'}]){
    assert.equal(compare([a[0]],[attempt(1,change)]).length,2)
  }
})
test('counts follow filters, not goal_seen before reset',()=>{
  const rows=[attempt(1),attempt(2,{},'reset'),attempt(3,{client:'192.0.2.1'},'unknown')]
  assert.deepEqual(stats(rows),{flows:3,ips:1,observed:1,failed:1,unknown:1})
  assert.deepEqual(filter(rows,['2001:db8::1'],'API','tcp','failed'),[rows[1]])
  assert.deepEqual(filter(rows,[],'192.0','','unknown'),[rows[2]])
  assert.deepEqual(filter(rows,[],'','udp'),[])
  assert.equal(stats([]).flows,0)
})
test('paired view separates sources, preserves repeats and requires exact unnamed endpoints',()=>{
  const a={...attempt(1),name_source:'sni'}
  const b={...attempt(2,{client:'2001:db8::3',remote:'2001:db8::4'}),name_source:'sni'}
  assert.equal(compare([a],[b]).length,2)
  assert.deepEqual(compare([a,a],[b],true).map(g=>[g.A.length,g.B.length]),[[2,1]])
  assert.equal(compare([a],[{...b,name_source:'dns'}],true).length,2)
  assert.equal(compare([attempt(1,{domain:null})],[attempt(2,{domain:null,remote:'192.0.2.2'})],true).length,2)
  assert.equal(compare([attempt(1,{domain:null})],[attempt(2,{domain:null,client:'2001:db8::3'})],true).length,1)
})
test('Live: uncertain ICMP attribution explains the local unknown',()=>{
  const row=attempt(1,{transport:'udp',goal:'udp_reply'},'unknown')
  row.result.reason='icmp_quote_uncertain'
  assert.match(explanation(row),/ICMP.*история заголовков.*несколько попыток/)
  assert.equal(stats([row]).unknown,1)
})
test('Live: mismatch is unknown and a shortened history preserves the late reset',()=>{
  const bad=attempt(1,{goal:'connect'},'unknown')
  bad.result.reason='handshake_mismatch'
  assert.match(explanation(bad),/SEQ.*ACK/)
  const late={...attempt(2,{},'reset'),omitted:173,last_ms:390}
  Object.assign(late.result,{reason:'reset_in',elapsed_ms:65})
  assert.match(explanation(late),/RST/)
  assert.equal(time(compare([late],[bad])[0].A[0].result.elapsed_ms),'65 мс')
  assert.deepEqual(stats([late,bad]),{flows:2,ips:1,observed:0,failed:1,unknown:1})
})
test('latencies, IPv6 and missing TLS evidence',()=>{
  assert.equal(time(0),'0 мс')
  assert.equal(time(null),'—')
  assert.equal(endpoint('2001:db8::1',443),'[2001:db8::1]:443')
  assert.match(explanation({flow:{},result:{reason:'ack_only',expected:'server_hello'}}),/ACK.*ServerHello/)
})

test('a DNS error can precede the goal or follow a successful answer',()=>{
  const row=attempt(4,{goal:'dns',transport:'udp'},'dns_error')
  row.result.reason='dns_negative'
  assert.match(explanation(row),/Цель не достигнута/)
  row.result.goal_seen=true
  assert.doesNotMatch(explanation(row),/Цель не достигнута/)
  assert.equal(stats([row]).failed,1)
  assert.equal(stats([row]).observed,0)
})
