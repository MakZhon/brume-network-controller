<script lang="ts">
  import { Box, Cpu, ShieldCheck, Terminal } from '@lucide/svelte'
  import type { Snapshot } from './api'
  import { display, value } from './display'

  let { data }: { data: Snapshot['data'] } = $props()
  const platform = $derived(value(data.system.platform))
  const engine = $derived(data.engines[0])
  const firewall = $derived(data.firewall)
</script>

<div class="details">
  <section class="card">
    <h2><Cpu />Платформа</h2>
    {#if platform}
      <dl>
        <div><dt>Модель</dt><dd>{platform.model} · {platform.board}</dd></div>
        <div><dt>Ядро</dt><dd>{platform.uname}</dd></div>
        <div><dt>CPU</dt><dd>{platform.cpu} · {platform.cores} ядра</dd></div>
        <div><dt>Свободно на flash</dt><dd>{platform.flash_free_kib / 1024} МиБ</dd></div>
        <div><dt>Возможности procd</dt><dd>{platform.procd_capabilities.join(', ')}</dd></div>
      </dl>
    {:else}{display(data.system.platform)}{/if}
  </section>
  <section class="card">
    <h2><ShieldCheck />Правила FORWARD</h2>
    <dl>
      <div><dt>Скрипт</dt><dd>{platform?.firewall_script ?? 'Неизвестно'}</dd></div>
      <div><dt>Правила NFQUEUE {firewall.queue}</dt><dd>{display(firewall.rules, rules => String(rules.length))}</dd></div>
      {#each value(firewall.rules) ?? [] as rule}
        <div><dt>{rule.protocol.toUpperCase()}</dt><dd>{rule.bytes.toLocaleString('ru-RU')} байт</dd></div>
      {/each}
      <div><dt>Управление</dt><dd>Внешнее</dd></div>
      <div><dt>Воспроизведение видео</dt><dd>{display(data.playback)}</dd></div>
    </dl>
  </section>
  <section class="card">
    <h2><Terminal />Процессы nfqws2</h2>
    <dl>
      <div><dt>Служба запуска</dt><dd>{platform?.boot_service ?? 'Неизвестно'}</dd></div>
      <div><dt>Активная очередь</dt><dd>{display(engine.active_queue)}</dd></div>
      <div><dt>Последний код выхода</dt><dd>{display(engine.last_exit)}</dd></div>
      {#each value(engine.processes) ?? [] as p}
        <div><dt>PID {p.pid}</dt><dd><code>{p.argv.join(' ')}</code></dd></div>
      {:else}
        <div><dt>Процессы</dt><dd>{display(engine.processes, () => 'Не найдены')}</dd></div>
      {/each}
    </dl>
  </section>
  <section class="card">
    <h2><Box />Контрольные суммы</h2>
    <p>SHA-256 из тестового снимка, без проверки файлов.</p>
    <dl class="hashes">
      <div><dt>Профиль</dt><dd><code>{platform?.profile_sha256 ?? 'Неизвестно'}</code></dd></div>
      <div><dt>Релиз</dt><dd><code>{platform?.release_sha256 ?? 'Неизвестно'}</code></dd></div>
    </dl>
  </section>
</div>
