// Run from the project root with a locally installed playwright-core and Chromium.
const {chromium}=require('playwright-core')
const {spawn}=require('node:child_process')
const fs=require('node:fs'), path=require('node:path'), os=require('node:os')
const {once}=require('node:events'),assert=require('node:assert/strict')
const tmp=prefix=>fs.mkdtempSync(path.join(os.tmpdir(),prefix))
const shots=process.env.BNC_SCREENS||tmp('bnc-library-shots-')
fs.mkdirSync(shots,{recursive:true})
const work=tmp('bnc-library-'), exe=path.resolve('controller/target/debug/brume-controller')
const tcp='youtube-video-tcp',base='/api/v1/management/library/'
let browser,server,origin,token,p,phase,width,unexpected=0,errors=0
const log=[]
async function start(){
  const listener=require('node:net').createServer()
  listener.listen(0,'127.0.0.1')
  await once(listener,'listening')
  const addr='127.0.0.1:'+listener.address().port
  await new Promise(ok=>listener.close(ok))
  origin='http://'+addr
  server=spawn(exe,[],{cwd:work,env:{BNC_LISTEN:addr,BNC_MODE:'manage-local'},stdio:['ignore','pipe','ignore']})
  await new Promise((ok,fail)=>{
    const timer=setTimeout(()=>fail(Error('start timeout')),10000)
    server.once('error',fail)
    server.once('exit',()=>fail(Error('child exited')))
    server.stdout.once('data',s=>{clearTimeout(timer);s.includes(addr)?ok():fail(Error('unexpected address'))})
  })
  const next=fs.readFileSync(path.join(work,'local/m3c/token'),'utf8').trim()
  assert(/^[a-f0-9]{64}$/.test(next)&&next!==token)
  token=next
}
async function stop(){
  if(!server||server.exitCode!=null||server.signalCode)return
  const closed=once(server,'exit')
  server.kill()
  const timer=setTimeout(()=>server.kill('SIGKILL'),7000)
  try{await closed}finally{clearTimeout(timer)}
}
// Fixture preparation and independent assertions against the child's actual DB.
async function api(op,data){
  assert(server.exitCode===null&&!server.signalCode)
  const res=await fetch(origin+(op==='stand'?'/api/v1/management/state':base+op),{
    method:data?'POST':'GET',headers:{Authorization:`Bearer ${token}`,Origin:origin,'Content-Type':'application/json'},
    redirect:'error',body:data?JSON.stringify(data):undefined,signal:AbortSignal.timeout(9000)})
  assert.equal(res.status,200,op)
  return res.json()
}
async function login(){
  const page=await browser.newPage({viewport:{width,height:width===390?844:1020},serviceWorkers:'block'})
  page.setDefaultTimeout(8000)
  page.on('pageerror',()=>errors++)
  await page.route('**/*',r=>{
    const req=r.request(),url=new URL(req.url()),op=url.pathname.slice(base.length)
    if(url.origin===origin&&!url.search&&server.exitCode===null&&(
      req.method()==='GET'||req.method()==='POST'&&url.pathname.startsWith(base)&&
      ['list','get','history','validate','assess','create','revise','delete','assign','unassign'].includes(op))){
      if(req.method()==='POST')log.push(op)
      return r.continue()
    }
    unexpected++;return r.abort()
  })
  await page.goto(origin)
  await page.locator('input[type=password]').fill(token)
  await page.getByRole('button',{name:'Войти',exact:true}).click()
  await page.locator('.pick').first().waitFor()
  return page
}
const button=(name,scope=p)=>scope.getByRole('button',{name,exact:true})
const click=(name,scope=p)=>button(name,scope).click()
const dlg=()=>p.locator('dialog:modal').last()
const visible=s=>p.getByText(s,{exact:false}).filter({visible:true}).first().waitFor()
const field=k=>p.locator(`[data-field="${k}"]`)
const pick=id=>p.locator(`[data-strategy="${id}"]`)
const row=id=>p.locator(`[data-rule="${id}"]`)
const text=async (locator,expected)=>{await locator.filter({hasText:expected}).first().waitFor()}
const preview=s=>text(p.locator('[data-preview]'),s)
const card=s=>text(p.locator('.info h2'),s)
const use=async id=>{
  const search=dlg().getByLabel('Найти метод')
  await search.fill(id)
  await click('Добавить шаг',dlg().locator(`[data-method="${id}"]`))
}
async function snap(name){
  await p.evaluate(()=>document.fonts.ready)
  if(!await dlg().count())await p.evaluate(()=>window.scrollTo(0,0))
  if(await p.locator('.edit-grid').count()){
    const [left,right]=await p.locator('.edit-grid>section').evaluateAll(els=>els.map(e=>e.getBoundingClientRect().toJSON()))
    assert(width===390?left.bottom<=right.top:left.right<=right.left,name)
  }
  assert.equal(await p.locator('input[type=password]').count(),0)
  assert.equal(await p.evaluate(()=>document.documentElement.scrollWidth),width,name)
  assert.deepEqual(await p.evaluate(()=>[...document.querySelectorAll('.lib button,.side button,.lib dialog')]
    .filter(el=>el.offsetWidth&&el.getBoundingClientRect().right>innerWidth+1).map(el=>el.tagName)),[],name)
  await p.screenshot({path:path.join(shots,`${width}-${name}.png`),fullPage:!(await dlg().count())})
}
const list=async()=>{if(width===390&&await button('К списку').isVisible())await click('К списку')}
async function editNew(name,method,context='tcp:client_hello'){
  await click('Создать стратегию')
  await dlg().getByLabel('Название').fill(name)
  await dlg().getByLabel('Какие данные обрабатываем').selectOption(context)
  await click('Выбрать первый метод')
  await use(method)
}
async function save(name,rev=1){
  await click(rev===1?'Сохранить в библиотеку':'Сохранить новую версию')
  await card(`${name} · v${rev}`)
}
async function assign(id,shot=false){
  await click('Назначить',p.locator('.info'))
  await dlg().getByText('YouTube · Видео · TCP 443',{exact:false}).first().click()
  await visible('Протокол в правиле не указан')
  assert(await button('Назначить',dlg()).isDisabled())
  if(shot){
    await snap('05-warning')
    await click('Отмена')
    assert.equal(log.filter(s=>s==='assign').length,0)
    return assign(id)
  }
  await dlg().getByRole('checkbox').check()
  await click('Назначить',dlg())
  await visible('Назначено локально.')
  await card(id)
}
async function acceptance(){
  phase='initial'
  p=await login()
  const first=await api('state'), stand=(await api('stand')).state
  assert.equal(await p.locator('.pick').count(),6)
  assert.equal(first.rules.length,5)
  assert.equal((await api('methods')).methods.length,26)
  await p.getByText(/Загрузка шагов:/).waitFor({state:'hidden'})
  await snap('01-library')
  if(width===1440){
    await p.setViewportSize({width:1280,height:960});width=1280
    await snap('01-library')
    await p.setViewportSize({width:1440,height:1020});width=1440
  }
  phase='from rule'
  await click('Правила')
  await snap('02-rules')
  await row(tcp).getByText(/Разделение имени/).click()
  await card('Разделение имени · v1')
  await snap('02-from-rule')
  await click('Изменить копию')
  await click('Закрыть редактор')
  await click('Закрыть без сохранения')
  assert.equal((await api('list',{})).items.length,6)
  phase='create'
  const name='Мой вариант'
  await editNew(name,'multisplit')
  await preview('ww.example.com')
  await visible('Структура проверена · Не проверялась в работе')
  await snap('03-create')
  const offset=()=>p.getByLabel('Смещение · pos 1',{exact:true})
  await offset().fill('3')
  await preview('host+3')
  assert.equal(await p.locator('.viz .seg').count(),2)
  assert.match(await p.locator('.viz .seg').first().innerText(),/^www/)
  assert.match(await p.locator('.viz .seg').last().innerText(),/^\.example\.com/)
  await visible('Структура проверена · Не проверялась в работе')
  await snap('04-host3')
  await save(name)
  const sid=(await api('list',{})).items.find(i=>i.name===name).strategy_id
  phase='assign'
  await assign(name,true)
  const now=await api('state')
  assert.deepEqual(now.rules.filter(r=>r.binding_id!==tcp),first.rules.filter(r=>r.binding_id!==tcp))
  assert.equal(now.rules.find(r=>r.binding_id===tcp).assignment.strategy_id,sid)
  phase='revise'
  await click('Изменить')
  await offset().fill('4')
  await save(name,2)
  await visible('Правило по-прежнему использует v1')
  await click('История версий · 2')
  await dlg().getByText(/Мой вариант · v1/).waitFor()
  await snap('06-history')
  await click('Закрыть',dlg())
  await click('Удалить стратегию')
  await visible('Сначала снимите назначения')
  assert.equal(await button('Удалить все версии').count(),0)
  await click('Закрыть',dlg())
  phase='restart'
  await p.close();await stop();await start();p=await login()
  await click('Правила')
  await row(tcp).getByText(/Мой вариант · v1/).click()
  await card('Мой вариант · v1')
  await preview('host+3')
  await snap('07-pinned-v1')
  await click('Открыть последнюю v2')
  await preview('host+4')
  await assign(name)
  await click('История версий · 2')
  await dlg().getByText(/Мой вариант · v1/).first().click()
  await preview('host+3')
  await assign(name)
  phase='disabled usage'
  const s=await api('state')
  assert.equal(s.rules.find(r=>r.binding_id===tcp).assignment.revision,1)
  s.catalog.bindings.find(r=>r.id===tcp).enabled=false
  await api('catalog',{catalog:s.catalog,component_names:s.component_names,expected_generation:s.catalog_generation})
  await click('Перечитать библиотеку')
  await card('Мой вариант · v1')
  await click('Удалить стратегию')
  await dlg().getByText(/v1 · Выключено/).waitFor()
  await click('Закрыть',dlg())
  await click('Правила')
  await click('Сменить',row(tcp))
  await click('Снять назначение',dlg())
  await click('Снять назначение',dlg())
  await visible('Назначение снято')
  assert.equal((await api('state')).rules.find(r=>r.binding_id===tcp).assignment,null)
  await click('Стратегии');await list();await pick(sid).click()
  await click('Удалить стратегию');await click('Удалить все версии')
  await visible('Стратегия удалена')
  assert.equal((await api('list',{})).items.length,6)
  phase='links'
  await editNew('Два шага','tls_client_hello_clone')
  await click('Добавить шаг');await use('fake')
  await p.getByLabel('Источник · blob').selectOption({index:1})
  await visible('Структура проверена · Не проверялась в работе')
  await snap('08-source')
  await click('Выше')
  await visible('должен быть раньше')
  assert(await button('Сохранить в библиотеку').isDisabled())
  await snap('09-broken')
  await click('Ниже')
  await save('Два шага')
  await visible('Результат шага 1')
  await click('Изменить')
  await p.locator('.left .step').last().click()
  await p.getByLabel('Источник · blob').selectOption('')
  await p.getByLabel('Имя ресурса · blob').fill('external_sample')
  await save('Два шага',2)
  await visible('Внешняя ссылка')
  await click('Изменить')
  await save('Два шага',2)
  await visible('Без изменений. Новая версия не создана.')
  await list()
  await pick('split').click()
  await card('Разделение имени · v1')
  await preview('host+1')
  await click('Изменить копию')
  await p.getByLabel('Название стратегии').fill('Отдельная копия')
  await save('Отдельная копия')
  assert.equal((await api('get',{strategy_id:'split',revision:1})).strategy.name,'Разделение имени')
  await click('Правила')
  await click('Сменить',row(tcp))
  await dlg().getByText(/Размер датаграммы · v1/).click()
  await visible('Несовместимо')
  assert(await button('Назначить',dlg()).isDisabled())
  await click('Отмена',dlg())
  await click('Стратегии')
  if(width===390){
    await list()
    const search=p.getByLabel('Поиск по имени или методу')
    await search.fill('multisplit')
    await pick('split').click()
    await list()
    assert.equal(await search.inputValue(),'multisplit')
  }
  assert.deepEqual((await api('stand')).state,stand)
  console.log(width,'acceptance, restart, links OK')
}

async function coverage(){
  const cat=await api('methods')
  const groups=cat.group_catalog.groups, shared=groups.flatMap(g=>g.parameters)
  assert.deepEqual([cat.methods.length,cat.methods.flatMap(m=>m.parameters).length,
    groups.length,shared.length,shared.filter(a=>!a.field.unsupported).length,cat.position_catalog.markers.length],[26,86,7,34,31,8])
  const types=new Set()
  const enable=async key=>field(key).locator('input[type=checkbox]').first().check()
  const abandon=async()=>{await click('Закрыть редактор');await click('Закрыть без сохранения')}
  for(const m of cat.methods){
    phase='catalog '+m.id
    await click('Методы')
    await click('Подробнее',p.locator(`[data-method="${m.id}"]`))
    await text(dlg().locator('[data-preview]'),m.id)
    await click('Создать стратегию',dlg())
    await click('Открыть конструктор')
    const expected=[...m.parameters.map(a=>[a.key,a]),...groups.filter(g=>m.groups.includes(g.id))
      .flatMap(g=>g.parameters.map(a=>[`${g.id}.${a.key}`,a]))]
    const actual=await p.locator('[data-field]').evaluateAll(els=>els.map(e=>[e.dataset.field,e.dataset.kind]))
    assert.deepEqual(actual,expected.map(([k,a])=>[k,typeof a.field==='string'?a.field:Object.keys(a.field)[0]]))
    for(const [k,a] of expected){
      const kind=typeof a.field==='string'?a.field:Object.keys(a.field)[0]
      if(kind==='unsupported'){
        assert.equal(await field(k).locator('input,select').count(),0)
        assert((await field(k).textContent()).includes(a.field.unsupported))
        continue
      }
      if(types.has(kind))continue
      if(k.includes('.'))await p.locator(`[data-group="${k.split('.')[0]}"]`).evaluate(e=>e.open=true)
      if(kind!=='flag'){
        if(await field(k).locator('input').first().isDisabled()&&!a.required)continue
        await enable(k)
      }
      assert(await field(k).locator('select,input:not(:first-child),.controls input').count()>0,k)
      types.add(kind)
    }
    if(['wsize','wssize','wssize_fixer','http_hostcase','tls_client_hello_clone','udplen','fake'].includes(m.id)){
      const [label,value,after]=m.id==='http_hostcase'?['spell','HOST','HOST:']:
        m.id==='tls_client_hello_clone'?['blob','copied','copied']:
        m.id==='fake'?['Имя ресурса · blob','template','template']:
        m.id==='udplen'?['increment','-11','149 байт']:['wsize','3000','3000 байт']
      await p.getByLabel(label,{exact:true}).fill(value)
      await preview(after)
    }
    await abandon()
  }
  assert.equal(types.size,19,[...types].join(','))
  phase='roundtrip'
  await editNew('Повторы','multisplit','tcp:data')
  await p.getByLabel('Тип позиции · pos 1').selectOption('')
  await p.getByLabel('Число · pos 1').fill('-1')
  await click('Добавить точку');await click('Добавить точку')
  await p.getByLabel('Тип позиции · pos 3').selectOption('')
  await p.getByLabel('Число · pos 3').fill('-1')
  await field('optional').locator('select').selectOption('false')
  await p.locator('[data-group=payload] summary').click()
  await enable('payload.payload')
  await field('payload.payload').getByText('http_req',{exact:true}).click()
  await click('Добавить шаг');await use('oob')
  await enable('urp')
  await p.getByLabel('Вид urp').selectOption('position')
  await p.getByLabel('Смещение · urp').fill('-2')
  await save('Повторы')
  const id=(await api('list',{})).items.find(x=>x.name==='Повторы').strategy_id
  const steps=(await api('get',{strategy_id:id,revision:1})).strategy.steps
  assert.deepEqual(steps[0].arguments,[{key:'pos',value:[-1,{marker:'host',offset:1},-1]},{key:'optional',value:false}])
  assert.deepEqual(steps[0].group_arguments,[{group:'payload',arguments:[{key:'payload',value:['http_req']}]}])
  assert.deepEqual(steps[1].arguments,[{key:'urp',value:{position:{marker:'host',offset:-2}}}])
  console.log('Catalog, fields, diagrams and persisted typed values OK')
}

async function conflicts(){
  phase='two tabs'
  const other=await login()
  await click('Изменить')
  await other.locator('.pick').filter({hasText:'Повторы'}).click()
  await click('Изменить',other)
  const name=page=>page.getByLabel('Название стратегии')
  await name(other).fill('Вторая вкладка')
  await name(p).fill('Первая вкладка')
  await save('Первая вкладка',2)
  await click('Сохранить новую версию',other)
  await other.getByText(/Данные изменились в другой вкладке/).waitFor()
  assert.equal(await name(other).inputValue(),'Вторая вкладка')
  await click('Сохранить как отдельную',other)
  await text(other.locator('.info h2'),'Вторая вкладка · v1')
  await other.close()
  phase='late read'
  let release
  const hold=new Promise(ok=>release=ok)
  const delay=async r=>{
    const response=await r.fetch()
    if(r.request().postDataJSON().strategy_id==='split')await hold
    await r.fulfill({response})
  }
  await p.route('**/library/get',delay)
  await click('Перечитать библиотеку')
  await pick('split').click()
  await pick('clone').click()
  await card('Копия и имитация')
  release()
  await p.getByText(/Загрузка шагов:/).waitFor({state:'hidden'})
  await card('Копия и имитация')
  await p.unroute('**/library/get',delay)
  phase='pending during editing'
  await click('Изменить копию')
  await p.locator('.left .step').last().click()
  await name(p).fill('Сохранённый ввод')
  await click('Добавить шаг')
  const pending=async r=>{
    const response=await r.fetch(),data=await response.json()
    data.state.pending={id:'probe',generation:data.state.generation,from:data.state.active,to:data.state.active,stage:'waiting'}
    data.remaining_ms=49000
    await r.fulfill({response,json:data})
  }
  await p.route('**/management/state',pending)
  await visible('Ожидает решения')
  assert.equal(await dlg().count(),0)
  await button('Оставить').click({trial:true})
  await p.unroute('**/management/state',pending)
  await dlg().waitFor()
  await p.keyboard.press('Escape')
  await preview('Дополнительное')
  assert.equal(await name(p).inputValue(),'Сохранённый ввод')
  phase='lost create response'
  let writes=0
  const lost=async r=>{writes++;const response=await r.fetch();assert(response.ok());await r.abort()}
  await p.route('**/library/create',lost)
  await button('Сохранить в библиотеку').click({clickCount:2})
  await visible('Ответ на запись потерян')
  assert.equal(writes,1)
  assert.equal((await api('list',{})).items.filter(i=>i.name==='Сохранённый ввод').length,1)
  await p.unroute('**/library/create',lost)
  await click('Закрыть редактор');await click('Закрыть без сохранения')
  phase='unavailable'
  const unavailable=r=>r.fulfill({status:503,json:{code:'unavailable',message:'Ошибка'}})
  await p.route('**/library/state',unavailable)
  await click('Перечитать библиотеку')
  await visible('Библиотека недоступна')
  await click('Управление стендом')
  await visible('demo-v1')
  await p.unroute('**/library/state',unavailable)
  phase='pagination'
  const strategy={name:'Дубликат',transport:'tcp',event:'data',steps:[{id:'first',method:'drop',arguments:[]}]}
  for(let i=0;i<52;i++)await api('create',{strategy})
  const page2=await api('list',{offset:50,limit:50})
  const item=page2.items.find(i=>i.name==='Дубликат')
  await api('revise',{strategy_id:item.strategy_id,expected_revision:1,strategy:{...strategy,steps:[{id:'first',method:'rst',arguments:[]}]}})
  await click('Стратегии');await click('Перечитать библиотеку',p.locator('.topbar'))
  await p.getByLabel('Поиск по имени или методу').fill('rst')
  await pick(item.strategy_id).waitFor()
  await p.getByText(/Загрузка шагов:/).waitFor({state:'hidden'})
  assert.equal(await p.locator('.pick').count(),1)
  await click('Выйти')
  await p.locator('input[type=password]').waitFor()
  console.log('Conflicts, delayed/lost responses, pending, outage, pagination OK')
}

async function main(){
  browser=await chromium.launch({executablePath:process.env.BNC_CHROMIUM})
  for(width of [1440,390]){
    await start()
    await acceptance()
    if(width===1440){await coverage();await conflicts()}
    await p.close();await stop()
    fs.rmSync(path.join(work,'local'),{recursive:true,force:true})
    log.length=0
  }
  assert.equal(errors,0);assert.equal(unexpected,0)
  console.log('Browser checks passed. Screenshots:',shots)
}
main().catch(e=>{
  console.error('Failed:',phase,e.message.split('\n')[0].replace(/[a-f0-9]{64}/g,'[redacted]'),
    e.stack.split('\n').filter(s=>s.includes('browser.cjs:')).join('\n'))
  process.exitCode=1
}).finally(async()=>{
  try{await browser?.close()}finally{await stop();fs.rmSync(work,{recursive:true,force:true})}
})
