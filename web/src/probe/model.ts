export type Side = 'A' | 'B'
export const sides: Side[] = ['A','B']
export const goals = {dns:'DNS', connect:'Соединение TCP', tls:'TLS', tcp_data:'Данные TCP', udp_reply:'Ответ UDP'}
export const statuses = {
  observed:'Цель достигнута', timeout:'Таймаут', reset:'Сброс',
  dns_error:'Ошибка DNS', unreachable:'Ошибка ICMP', unknown:'Без оценки',
}
export type Row = {
  last_ms?:number; omitted?:number; name_source?:'dns'|'sni'|null; qtype?:number|null
  flow: {
    id:number; client:string; remote:string; client_port:number; remote_port:number
    domain:string|null; transport:'tcp'|'udp'; goal:keyof typeof goals
    existing:boolean; complete:boolean; events:{ms:number; kind:string; bytes:number}[]
  }
  packets_in:number; packets_out:number; bytes_in:number; bytes_out:number
  first_reverse_ms:number|null; first_inbound_payload_ms:number|null
  result:{
    status:keyof typeof statuses; last:string|null; expected:string|null
    goal_seen:boolean; elapsed_ms:number|null; reason:string
  }
}
export type Quality = {
  packets_in:number; packets_out:number; bytes_in:number; bytes_out:number
  dropped:number|null; unsupported:number; skipped:number; truncated:number; unread:number
  unrelated:number; localized:number; unlocated:number
  verified_visibility:boolean; omitted_events:number; nodes:number
}
export type Report = { window_ms:number; wait_ms:number; rows:Row[]; quality?:Quality; clients?:string[] }
export const time = (ms:number|null) => ms===null?'—':`${ms} мс`
export const endpoint = (ip:string,port:number) => `${ip.includes(':')?`[${ip}]`:ip}:${port}`
export const outcome = (r:Row) => ['observed','unknown'].includes(r.result.status)?r.result.status:'failed'
export function stats(rows:Row[]) {
  const observed=rows.filter(r=>outcome(r)==='observed').length
  const unknown=rows.filter(r=>outcome(r)==='unknown').length
  return {flows:rows.length,ips:new Set(rows.map(r=>r.flow.remote)).size,observed,failed:rows.length-observed-unknown,unknown}
}
export function filter(rows:Row[],clients:string[],text:string,transport:string,result='') {
  const query=text.trim().toLowerCase()
  return rows.filter(r=>{
    const f=r.flow
    return (!clients.length||clients.includes(f.client)) && (!transport||transport===f.transport)
      && (!result||result===outcome(r))
      && [f.domain??'',f.remote,f.client].some(s=>s.toLowerCase().includes(query))
  })
}
export function compare(a:Row[],b:Row[],paired=false) {
  const groups=new Map<string,{A:Row[];B:Row[];flow:Row['flow']}>()
  for(const side of sides) for(const row of side==='A'?a:b) {
    const f=row.flow
    const key=JSON.stringify([paired?row.name_source:f.client,paired&&f.domain?null:f.remote,f.transport,f.remote_port,f.goal,f.domain?.toLowerCase()??null])
    const group=groups.get(key)??{A:[] as Row[],B:[] as Row[],flow:f}
    group[side].push(row)
    groups.set(key,group)
  }
  return [...groups.values()]
}
export const steps:Record<string,string> = {
  dns_query:'Вопрос DNS',dns_answer:'Ответ DNS',dns_error:'Ошибка DNS',
  syn:'SYN',syn_ack:'SYN-ACK',established:'Соединение TCP',ack_out:'ACK',ack_in:'ACK',
  client_hello:'ClientHello',server_hello:'ServerHello',data_out:'Данные TCP →',data_in:'Данные TCP ←',
  udp_out:'Датаграмма UDP →',udp_in:'Датаграмма UDP ←',reset_in:'RST',reset_out:'RST',icmp_error:'Ошибка ICMP',
}
export const outgoing = new Set(['dns_query','syn','ack_out','client_hello','data_out','udp_out','reset_out'])
export function explanation({result:r,flow:f}:Row) {
  const missing=`${r.expected?steps[r.expected]:'Ответ'} за время наблюдения не зафиксирован.`
  const reasons:Record<string,string>={
    ack_only:`Получен ACK. ${missing}`,reply_not_seen:missing,
    no_request:'Исходный запрос не виден.',short_window:'После последней отправки прошло недостаточно времени для оценки.',
    capture_gap:'Часть наблюдений потеряна. Результат неизвестен.',
    visibility_unknown:'Полнота видимости не подтверждена. Отсутствие ответа нельзя оценить.',
    existing_stream:'Начало TCP не видно. Нельзя подтвердить отдельную операцию.',
    handshake_mismatch:'Номера SEQ или ACK не согласуются с рукопожатием TCP. Установка соединения не подтверждена.',
    ambiguous_order:'Неоднозначный порядок событий. Нельзя уверенно связать ответ с запросом.',
    client_step_not_seen:'Следующий шаг клиента не зафиксирован.',
    reset_in:'Получен сброс соединения (RST).',reset_out:'Клиент отправил сброс (RST).',
    icmp_error:'Получена связанная ошибка ICMP.',
    icmp_quote_uncertain:'Ошибку ICMP нельзя однозначно связать с попыткой: история заголовков сокращена или подходят несколько попыток.',
    dns_negative:r.goal_seen?'Резолвер вернул ошибку DNS.':'Резолвер вернул ошибку DNS. Цель не достигнута.',
    goal_observed:f.goal==='tls'?'Получен ServerHello. Завершение TLS не проверено.':`Наблюдалось событие: ${steps[r.last??'']}.`,
  }
  return reasons[r.reason]??'Недостаточно данных.'
}
