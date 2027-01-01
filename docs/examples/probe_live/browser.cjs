// Linux lab only. The child has no real interface configuration.
const fs=require('node:fs'),path=require('node:path'),os=require('node:os')
const assert=require('node:assert/strict'),{once}=require('node:events')
const {spawn}=require('node:child_process'),{chromium}=require('playwright-core')
const work=fs.mkdtempSync(path.join(os.tmpdir(),'live-lab-'))
const screens=process.env.BNC_SCREENS||fs.mkdtempSync(path.join(os.tmpdir(),'live-shots-'))
const binary=path.resolve(process.argv[2]||'controller/target/debug/brume-controller')
let origin,browser,child,token
async function start(){
  fs.mkdirSync(screens,{recursive:true})
  const server=require('node:net').createServer()
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  const addr='127.0.0.1:'+server.address().port
  await new Promise(resolve=>server.close(resolve))
  origin='http://'+addr
  child=spawn(binary,[],{cwd:work,env:{BNC_MODE:'probe-live',BNC_LISTEN:addr,BNC_PROBE_SOURCE:'fixture'},stdio:['ignore','pipe','pipe']})
  browser=await chromium.launch({executablePath:process.env.BNC_CHROMIUM})
  const secret=path.join(work,'probe-fixture','token')
  assert.equal(fs.statSync(secret).mode&0o777,0o600)
  assert.equal(fs.statSync(path.dirname(secret)).mode&0o777,0o700)
  token=fs.readFileSync(secret,'utf8')
  assert.match(token,/^[0-9a-f]{64}$/)
}
async function run(width){
  const page=await browser.newPage({viewport:{width,height:width===390?844:1000},serviceWorkers:'block'})
  page.setDefaultTimeout(9000)
  const errors=[]
  page.on('pageerror',e=>errors.push(e.name))
  let lose=true,expire=false
  let decision='',held,release
  const decisions=[]
  await page.route('**/*',async route=>{
    const req=route.request(),url=new URL(req.url())
    if(url.origin!==origin||url.search||child.exitCode!==null){errors.push('outside');return route.abort()}
    if(url.pathname.endsWith('/start')&&lose){
      lose=false
      const response=await route.fetch()
      assert.equal(response.status(),200)
      return route.abort()
    }
    if(expire&&url.pathname.endsWith('/start'))return route.fulfill({status:401})
    if(url.pathname.endsWith('/decide')){
      decisions.push(req.postData())
      const fault=decision
      decision=''
      if(fault==='undelivered'||fault==='twice'){
        if(fault==='twice')decision='undelivered'
        return route.abort()
      }
      if(fault==='lost'||fault==='leave'){
        const response=await route.fetch()
        assert.equal(response.status(),200)
        if(fault==='leave'){held();await new Promise(done=>release=done)}
        return route.abort()
      }
    }
    return route.continue()
  })
  const button=name=>page.getByRole('button',{name,exact:true})
  const click=name=>button(name).click()
  const see=text=>page.getByText(text,{exact:false}).first().waitFor()
  async function shot(name){
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
    assert(!(await page.locator('body').innerText()).includes(token))
    assert(!(await page.locator('body').innerText()).includes('PRIVATE-PROBE-CHECK'))
    await page.screenshot({path:path.join(screens,`${width}-${name}.png`),fullPage:true})
  }
  const record=async id=>{
    await page.getByLabel('IP клиентов').fill('192.0.2.'+id)
    await click('Начать')
  }
  page.on('dialog',d=>d.accept())
  await page.goto(origin)
  await page.getByLabel('Временный токен').fill(token)
  await click('Войти')
  await see('Учебный источник')
  await page.getByLabel('Секунды').fill('5')
  await record(14)
  await click('Повторить запуск')
  await see('Источник готов')
  await see('Узлов: 2')
  await shot('running')
  await page.getByText(/осталось [123] с/).waitFor()
  await click('Остановить')
  await click('Сохранить в A')
  await page.locator('[data-flow="1"]').click()
  await see('ServerHello за время наблюдения')
  await shot('detail')
  await click('Назад к списку')
  await page.getByLabel('Слот').selectOption('B')
  await record(15)
  await click('Сохранить в B')
  await click('Сравнить')
  await see('Групп: 4 · Общих: 0')
  await click('Разные клиенты')
  await page.getByLabel('Клиент A',{exact:true}).selectOption({label:'192.0.2.14'})
  await page.getByLabel('Клиент B',{exact:true}).selectOption({label:'192.0.2.15'})
  await see('Групп: 3 · Общих: 1')
  await see('Адреса серверов различаются')
  await see('65 мс')
  await shot('compare')
  async function decide(name,fault){
    const count=decisions.length
    decision=fault
    await click(name)
    if(fault==='twice')await click('Проверить решение')
    await button('Начать').waitFor()
    assert.equal(decisions.length-count,fault==='twice'?3:2)
    assert(decisions.slice(count).every(body=>body===decisions[count]))
  }
  await record(17)
  await see('Источник готов')
  await click('Остановить')
  await see('Нет наблюдений')
  await decide('Не сохранять','lost')
  await see('Групп: 3 · Общих: 1')
  await record(18)
  await see('Недостаточно прав')
  await see('Групп: 3 · Общих: 1')
  await record(16)
  await see('Потери ядра: 1')
  await click('Остановить')
  await decide('Заменить B','undelivered')
  await see('Наблюдение неполное')
  await shot('loss')
  await page.getByLabel('Слот').selectOption('A')
  await record(19)
  await see('опущено 173 событий')
  await click('Остановить')
  await decide('Заменить A','lost')
  await click('Строгое сравнение')
  await see('A · Показано 2 из 2')
  await see('B · Показано 2 из 2')
  assert((await page.locator('[data-summary=B]').innerText()).includes('Без оценки 2'))
  await click('Потоки')
  await page.locator('[data-side=A]').click()
  await page.locator('[data-flow="1"]').click()
  await see('Цель достигнута до ошибки за 65 мс')
  await see('Получен сброс')
  await shot('long-reset')
  await click('Все события (128)')
  assert.equal(await page.locator('.probe-detail li').count(),128)
  assert((await page.locator('.probe-detail li').last().innerText()).includes('RST'))
  await click('Назад к списку')
  await record(17)
  await see('Источник готов')
  await click('Остановить')
  await decide('Не сохранять','twice')
  await see('A · Показано 2 из 2')
  await record(15)
  await see('Узлов: 2')
  await click('Остановить')
  decision='leave'
  const committed=new Promise(resolve=>held=resolve)
  await click('Заменить A')
  await committed
  const cleared=page.waitForResponse(r=>r.url().endsWith('/clear')&&r.status()===200)
  await click('Выйти')
  await cleared
  release()
  await page.getByLabel('Временный токен').fill(token)
  await click('Войти')
  await see('Учебный источник')
  await record(15)
  await see('Узлов: 2')
  await click('Остановить')
  await click('Сохранить в A')
  await see('A · Показано 2 из 2')
  await click('Очистить')
  await page.locator('.sessions').waitFor({state:'detached'})
  expire=true
  await record(14)
  await see('Доступ истёк')
  assert.equal(await page.evaluate(()=>localStorage.length+sessionStorage.length),0)
  assert.deepEqual(errors,[])
  await page.close()
  console.log(`${width} OK`)
}
(async()=>{
  try{
    await start()
    for(const width of [1440,1280,390])await run(width)
    console.log(screens)
  }finally{
    await browser?.close()
    if(child&&child.exitCode===null){child.kill();await once(child,'exit')}
    fs.rmSync(work,{recursive:true,force:true})
  }
})().catch(e=>{console.error(e);process.exitCode=1})
