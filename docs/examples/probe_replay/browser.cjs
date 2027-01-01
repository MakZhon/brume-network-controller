// Run from the repository root. Only the child controller may receive requests.
const assert=require('node:assert/strict')
const fs=require('node:fs'),os=require('node:os'),path=require('node:path')
const {spawn}=require('node:child_process'),{once}=require('node:events')
const {chromium}=require('playwright-core')
const fixtures=path.resolve(process.env.KIT||'review','fixtures')
const work=fs.mkdtempSync(path.join(os.tmpdir(),'bnc-probe-'))
const shots=process.env.BNC_SCREENS||fs.mkdtempSync(path.join(os.tmpdir(),'bnc-shots-'))
const base='/api/v1/management/',replay=base+'probe/replay'
let child,browser,origin,token,phase

async function start(){
  fs.mkdirSync(shots,{recursive:true})
  const listener=require('node:net').createServer()
  listener.listen(0,'127.0.0.1')
  await once(listener,'listening')
  const addr='127.0.0.1:'+listener.address().port
  await new Promise(done=>listener.close(done))
  origin='http://'+addr
  child=spawn(path.resolve('controller/target/debug/brume-controller'),[],{
    cwd:work,env:{BNC_MODE:'manage-local',BNC_LISTEN:addr},stdio:['ignore','pipe','ignore']})
  const [line]=await once(child.stdout,'data',{signal:AbortSignal.timeout(10000)})
  assert(line.includes(addr))
  token=fs.readFileSync(path.join(work,'local/m3c/token'),'utf8').trim()
  assert(/^[0-9a-f]{64}$/.test(token))
  browser=await chromium.launch({executablePath:process.env.BNC_CHROMIUM})
}
async function run(width){
  phase=`${width}: login`
  const p=await browser.newPage({viewport:{width,height:width===390?844:1020},serviceWorkers:'block'})
  p.setDefaultTimeout(8000)
  let unexpected=0,errors=0,pending=false,simulation='',release,started,finished
  const posts=[]
  p.on('pageerror',()=>errors++)
  await p.route('**/*',async route=>{
    const req=route.request(),url=new URL(req.url()),op=url.pathname
    const get=req.method()==='GET'
    if(url.origin!==origin||url.search||child.exitCode!==null||
      !(get&&(['/', '/api/v1/status',base+'state',base+'library/state',base+'library/methods'].includes(op)||op.startsWith('/assets/'))||
        req.method()==='POST'&&[replay,base+'library/list',base+'library/get',base+'library/validate'].includes(op))){
      unexpected++;return route.abort()
    }
    // Only pending, transport failure, stale response and expiry are simulated.
    if(pending&&op===base+'state'){
      const response=await route.fetch(),json=await response.json()
      json.state.pending={id:'test',generation:json.state.generation,from:json.state.active,to:json.state.active,stage:'waiting'}
      json.remaining_ms=48000
      return route.fulfill({response,json})
    }
    if(op===replay){
      posts.push(req.postDataBuffer())
      if(simulation==='failure')return route.abort()
      if(simulation==='expired')return route.fulfill({status:401,json:{code:'unauthorized'}})
      if(simulation==='slow'){
        simulation=''
        const response=await route.fetch()
        await new Promise(resolve=>{release=resolve;started()})
        try{await route.fulfill({response})}finally{finished()}
        return
      }
    }
    return route.continue()
  })
  const button=name=>p.getByRole('button',{name,exact:true})
  const click=name=>button(name).click()
  const probe=p.locator('.probe')
  const side=s=>probe.locator(`[data-side=${s}]`).click()
  const flow=n=>probe.locator(`[data-flow="${n}"]`)
  const wait=(loc,txt)=>loc.filter({hasText:txt}).first().waitFor()
  const summary=(s,counts)=>wait(probe.locator(`[data-summary=${s}]`),'Показано '+counts)
  const example=async name=>{await click('Открыть пример');await click(name)}
  const upload=async source=>{
    const [chooser]=await Promise.all([p.waitForEvent('filechooser'),click('Импортировать сеанс')])
    await chooser.setFiles(typeof source==='string'?path.join(fixtures,source+'.json'):source)
  }
  const shot=async name=>{
    await p.evaluate(async()=>{await document.fonts.ready;window.scrollTo(0,0)})
    await p.mouse.move(0,0)
    await p.evaluate(()=>new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done))))
    assert.equal(await p.locator('input[type=password]').count(),0)
    assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth),width,name)
    assert(!((await p.locator('body').innerText()).includes(token)))
    await p.screenshot({path:path.join(shots,`${width}-${name}.png`),fullPage:true})
  }
  const login=async()=>{
    await p.locator('input[type=password]').fill(token);await click('Войти')
    await p.locator('.pick').first().waitFor()
    await p.locator('.side [aria-current=page]').filter({hasText:'Стратегии'}).waitFor()
    await click('Зондирование')
  }
  await p.goto(origin)
  await login()
  assert.equal(posts.length,0)
  await shot('01-start')
  phase=`${width}: TLS`
  await example('Главная');await summary('A','7 из 7')
  assert(posts[0].equals(fs.readFileSync(path.join(__dirname,'home.json'))))
  await shot('02-flows')
  await flow(2).focus();await p.keyboard.press('Enter')
  const card=probe.locator('.probe-detail')
  await wait(card,'Получен ACK. ServerHello')
  assert(await button('Назад к списку').evaluate(el=>el===document.activeElement))
  await shot('03-tls')
  await click('Назад к списку')
  assert(await flow(2).evaluate(el=>el===document.activeElement))
  await p.getByLabel('Результат',{exact:true}).selectOption('failed')
  await summary('A','3 из 7')
  await click('Сравнить');await example('Контроль')
  await summary('B','7 из 7')
  await wait(probe.locator('[data-attempt="B-2"]'),'65 мс')
  await shot('04-compare')
  await probe.locator('[data-attempt="B-2"]').click()
  await wait(card,'65 мс');await click('Назад к списку')
  await click('Сбросить фильтры')
  phase=`${width}: groups`
  await side('A');await upload('multi-a');await summary('A','8 из 8')
  await side('B');await upload('multi-b')
  await wait(probe.locator('[data-attempt="B-18"]'),'Цель достигнута')
  const groups=probe.locator('.group')
  const keys=await groups.evaluateAll(gs=>gs.map(g=>Array.from(g.querySelectorAll('[data-attempt]'),b=>b.dataset.attempt).join(',')))
  assert.deepEqual(keys.sort(),['A-1,B-18','A-2,B-1','A-3,B-8','A-4,B-22','A-5,B-15','A-6,A-7,B-21','A-8','B-9'].sort())
  await shot('05-groups')
  await click('192.0.2.14');await summary('A','5 из 8');await summary('B','4 из 7')
  await wait(probe.locator('[data-attempt="A-1"]'),'Таймаут')
  await wait(probe.locator('[data-attempt="A-2"]'),'Цель достигнута')
  await click('192.0.2.15');await summary('A','7 из 8');await summary('B','6 из 7')
  await shot('06-clients')
  await side('A');await click('Все');await click('Потоки')
  await p.getByLabel('Имя или IP').fill('2001:db8')
  await summary('A','1 из 8');await flow(3).click()
  await wait(card,'Цель достигнута до ошибки за 44 мс');await shot('07-ipv6')
  await click('Назад к списку');await summary('A','1 из 8')
  await click('Сбросить фильтры');await click('Адреса')
  assert.equal(await probe.locator('details').count(),4)
  await probe.locator('summary').filter({hasText:'203.0.113.53'}).click()
  await flow(4).click();await wait(card,'Неоднозначный порядок');await shot('08-dns')
  await click('Назад к списку');await click('Потоки')
  await p.getByLabel('Транспорт',{exact:true}).selectOption('udp')
  await click('192.0.2.14');await summary('A','1 из 8')
  phase=`${width}: invalid file`
  await upload('bad-duplicate');await wait(probe.locator('[role=alert]'),'повторяющиеся')
  assert(posts.at(-1).equals(fs.readFileSync(path.join(fixtures,'bad-duplicate.json'))))
  await summary('A','1 из 8');await flow(2).waitFor();await shot('09-rejected')
  const count=posts.length
  await upload({name:'file.json',mimeType:'application/json',buffer:Buffer.alloc(524289)})
  await wait(probe.locator('[role=alert]'),'512 КиБ');assert.equal(posts.length,count)
  await click('Стратегии');await click('Зондирование');await summary('A','1 из 8')
  await click('Сравнение');await summary('B','1 из 7')
  await click('Сбросить фильтры')
  phase=`${width}: failure and late response`
  simulation='failure';await example('Главная')
  await wait(probe.locator('[role=alert]'),'Не удалось');await summary('A','8 из 8')
  const ready=new Promise(resolve=>started=resolve),done=new Promise(resolve=>finished=resolve)
  simulation='slow';await example('Главная');await ready
  await example('Контроль');await summary('A','7 из 7')
  release();await done
  await wait(probe.locator('[data-side=A]'),'Контроль')
  await wait(probe.locator('[data-attempt="A-2"]'),'65 мс')
  phase=`${width}: pending and session`
  pending=true;await p.locator('#decision').waitFor()
  assert(!await probe.isVisible());assert(await button('Зондирование').isDisabled())
  pending=false;await summary('A','7 из 7')
  await click('Очистить');await wait(probe,'Разбор сеанса')
  assert.equal(await probe.locator('[data-summary]').count(),0)
  const sample=JSON.parse(fs.readFileSync(path.join(fixtures,'multi-a.json')))
  const payload=flows=>({name:'demo.json',mimeType:'application/json',
    buffer:Buffer.from(JSON.stringify({...sample,flows}).padEnd(524288))})
  phase=`${width}: client selection across views and replacements`
  const v4='192.0.2.14',v6='2001:db8::16'
  const selected=async (...ips)=>assert.deepEqual(
    (await probe.locator('.clients [aria-pressed=true]').allInnerTexts()).sort(),ips.sort())
  await upload('multi-a');await summary('A','8 из 8')
  await side('B');await upload(payload([sample.flows[0]]));await summary('B','1 из 1')
  await click('Сравнение');await click(v6);await summary('B','0 из 1')
  await click('Адреса');await selected(v6);await wait(probe,'нет совпадений')
  await click('Потоки');await summary('B','0 из 1')
  await side('A');await flow(3).click();await click('Назад к списку');await selected(v6)
  await click(v4);await summary('A','6 из 8')
  await side('B');await summary('B','1 из 1');await selected(v4,v6)
  await example('Главная');await summary('B','0 из 7');await selected(v4,v6)
  await click('Сравнение');await summary('A','6 из 8')
  await side('A');await upload('bad-duplicate')
  await wait(probe.locator('[role=alert]'),'повторяющиеся');await selected(v4,v6)
  const held=new Promise(resolve=>started=resolve),cancelled=new Promise(resolve=>finished=resolve)
  simulation='slow';await example('Контроль');await held
  await click('Отменить');release();await cancelled
  await summary('A','6 из 8');await selected(v4,v6)
  await upload(payload([sample.flows[0]]));await summary('A','1 из 1')
  await wait(probe.locator('[role=status]'),v6);await selected(v4,v6)
  await shot('10-missing-ip')
  await example('Главная');await summary('A','0 из 7');await selected(v4,v6)
  await wait(probe.locator('[role=status]'),v4)
  await click('Все');await summary('A','7 из 7');await summary('B','7 из 7')
  assert.equal(await probe.locator('[role=status]').count(),0)
  await click('Очистить')
  phase=`${width}: DNS goal and error clocks`
  const dns=sample.flows.find(f=>f.goal==='dns')
  const event=(kind,ms)=>({kind,ms,bytes:64})
  const question=event('dns_query',30),negative=event('dns_error',90)
  await upload(payload([
    {...dns,id:41,events:[question,negative]},
    {...dns,id:42,client_port:60002,events:[question,event('dns_answer',30),negative]},
  ]))
  await summary('A','2 из 2')
  await wait(probe.locator('[data-summary=A]'),/Сбоев\s*2/)
  await flow(41).click();await wait(card,'Цель не достигнута')
  await wait(card.locator('.timings > div'),/До ошибки DNS\s*60 мс/)
  await click('Назад к списку');await flow(42).click()
  await wait(card.locator('.timings > div'),/До цели\s*0 мс/)
  await wait(card,'Цель достигнута до ошибки за 0 мс')
  await click('Назад к списку');await click('Очистить')
  phase=`${width}: empty journal and limits`
  await upload(payload([]));await wait(probe,'Сеанс A пуст')
  const long={...sample.flows[2],domain:['a'.repeat(63),'b'.repeat(63),'example'].join('.'),
    events:Array.from({length:128},(_,i)=>({ms:0,kind:i?'data_in':'data_out',bytes:50}))}
  await upload(payload([long]));await summary('A','1 из 1')
  await flow(3).click();await wait(card,'0 мс')
  assert.equal(await card.locator('li').count(),8)
  await click('Все события (128)')
  assert.equal(await card.locator('li').count(),128)
  assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth),width)
  assert(await card.evaluate(el=>el.scrollWidth<=el.clientWidth))
  await click('Назад к списку')
  await p.getByLabel('Имя или IP').fill('missing.example')
  await wait(probe,'нет совпадений')
  await click('Сбросить фильтры')
  await example('Главная');await summary('A','7 из 7')
  simulation='expired';await example('Контроль')
  await p.locator('input[type=password]').waitFor()
  simulation='';await login();await wait(probe,'Разбор сеанса')
  await click('Выйти');await p.locator('input[type=password]').waitFor()
  phase=`${width}: draft`
  if(width===1440){
    await login();await click('Стратегии');await click('Изменить копию')
    const name=p.getByLabel('Название стратегии')
    await name.fill('Учебный черновик');await click('Зондирование');await click('Остаться')
    assert.equal(await name.inputValue(),'Учебный черновик')
    await click('Зондирование');await click('Закрыть без сохранения');await wait(probe,'Разбор сеанса')
  }
  await p.close()
  assert.equal(errors,0);assert.equal(unexpected,0)
  console.log(`${width}: OK, ${posts.length} replay requests`)
}
async function main(){
  try{
    await start()
    for(const width of [1440,1280,390])await run(width)
  }finally{
    try{await browser?.close()}finally{
      if(child?.pid&&child.exitCode===null&&!child.signalCode){
        const exit=once(child,'exit')
        child.kill()
        const timer=setTimeout(()=>child.kill('SIGKILL'),7000)
        try{await exit}finally{clearTimeout(timer)}
      }
      fs.rmSync(work,{recursive:true,force:true})
    }
  }
}
main().catch(e=>{console.error(phase,e.message.replaceAll(token||'__token__','[redacted]'));process.exitCode=1})
