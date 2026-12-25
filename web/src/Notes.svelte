<script lang="ts">
  import { onMount } from 'svelte'

  let { id, host }: { id: string; host: string } = $props()
  const key = $derived(`bnc.manual.v1:${id}:${host}`)
  const results = ['сразу', 'после повтора', 'не запустилось', 'пропуск']
  type Note = { device: string; task: string; time: string; result: string }
  let notes = $state.raw<Note[]>([])
  let device = $state('')
  let task = $state('')
  let result = $state('')
  let when = $state('')
  let warning = $state('')

  function load(): Note[] {
    const rows = JSON.parse(localStorage.getItem(key) ?? '[]')
    if (!Array.isArray(rows) || rows.length > 30) throw new Error()
    return rows.map(({ device, task, time, result }) => {
      if (typeof device !== 'string' || typeof task !== 'string' || typeof time !== 'string'
        || !Number.isFinite(Date.parse(time)) || !results.includes(result)) throw new Error()
      return { device, task, time, result }
    })
  }
  function update(edit?: (old: Note[]) => Note[]) {
    try {
      let rows = load()
      if (edit) {
        rows = edit(rows).slice(0, 30)
        if (rows.length) localStorage.setItem(key, JSON.stringify(rows))
        else localStorage.removeItem(key)
      }
      notes = rows
      warning = ''
      return true
    } catch {
      warning = 'Не удалось прочитать или сохранить отметки. Проверьте хранилище браузера.'
      return false
    }
  }
  onMount(() => {
    update()
    const sync = (e: StorageEvent) => { if (!e.key || e.key === key) update() }
    window.addEventListener('storage', sync)
    return () => window.removeEventListener('storage', sync)
  })
  function save(event: SubmitEvent) {
    event.preventDefault()
    const note = { device: device.trim(), task: task.trim(), time: new Date(when).toISOString(), result }
    if (update(rows => [note, ...rows])) {
      result = ''
      when = ''
    }
  }
  function download() {
    const data = { source: 'manual', site: id, host, observations: notes }
    const link = document.createElement('a')
    link.href = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' }))
    link.download = `manual-${id}.json`
    link.click()
    setTimeout(() => URL.revokeObjectURL(link.href), 1000)
  }
</script>

<details ontoggle={e => {
  if (e.currentTarget.open && !when) {
    const now = new Date()
    when = new Date(now.getTime() - now.getTimezoneOffset() * 60000).toISOString().slice(0, 16)
  }
}}>
  <summary>Ручная отметка · {notes.length}</summary>
  <p>Последние 30 отметок сайта хранятся только в этом браузере. На роутер не отправляются.
    На Monitor, инциденты и рейтинг не влияют.</p>
  <form onsubmit={save} autocomplete="off">
    <label>Псевдоним устройства<input required maxlength="48" pattern=".*\S.*" bind:value={device}/></label>
    <label>Задача<input required maxlength="96" pattern=".*\S.*" bind:value={task}/></label>
    <label>Местное время<input required type="datetime-local" bind:value={when}/></label>
    <label>Результат<select required bind:value={result}>
      <option value="">Выберите…</option>
      {#each results as r}<option>{r}</option>{/each}
    </select></label>
    <button disabled={!device.trim() || !task.trim() || !when || !result}>Сохранить</button>
  </form>
  {#each notes as n}
    <p>{new Date(n.time).toLocaleString('ru-RU')} · {n.device} · {n.task} · {n.result}</p>
  {/each}
  {#if notes.length}
    <button onclick={download}>Экспорт JSON</button>
    <button onclick={() => { if (confirm('Удалить все отметки этого сайта?')) update(() => []) }}>Удалить отметки</button>
  {/if}
</details>
{#if warning}<p role="alert">{warning}</p>{/if}

<style>
  details { max-width: min(960px, 80vw); overflow-wrap: anywhere }
  summary, button { cursor: pointer; color: #5740ce; font-weight: 550 }
  form { display: flex; flex-wrap: wrap; gap: 10px; align-items: end }
  input, select { display: block; position: static; opacity: 1; width: 180px; margin-top: 5px;
    padding: 7px; border: 1px solid #cbd0df; border-radius: 6px; font: inherit }
  input[type=datetime-local] { width: 210px }
  button { padding: 8px; margin-right: 6px }
  button:disabled { opacity: .5 }
  [role=alert] { color: #a23a36 }
</style>
