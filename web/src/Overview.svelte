<script lang="ts">
  import {
    Box, Clock3, Cpu, EthernetPort, Globe, Info, Layers, MemoryStick,
    Network, Router, ShieldCheck, Waypoints,
  } from '@lucide/svelte'
  import type { Snapshot } from './api'
  import Device from './Device.svelte'
  import { count, display, engineLabel, queueLabel, uptime, value } from './display'

  let { data }: { data: Snapshot['data'] } = $props()
  const system = $derived(data.system)
  const platform = $derived(value(system.platform))
  const engine = $derived(data.engines[0])
  const firewall = $derived(data.firewall)
  const memory = $derived(value(system.memory))
  const rules = $derived(value(firewall.rules))
  const total = $derived(rules?.reduce((sum, rule) => sum + rule.packets, 0) ?? 0)
  const profiles = $derived(value(engine.processes)?.map(p => p.argv.find(a => a.startsWith('@'))?.split('/').pop()))
</script>

{#snippet gauge(percent: number | undefined)}
  <div class="gauge">
    <svg viewBox="0 0 112 112" aria-hidden="true">
      <circle cx="56" cy="56" r="50" stroke="var(--track)" />
      {#if percent}
        <circle cx="56" cy="56" r="50" stroke="var(--accent)" pathLength="100"
          stroke-dasharray={`${percent} 100`} stroke-linecap="round" transform="rotate(-90 56 56)" />
      {/if}
    </svg>
    <strong>{#if percent === undefined}—{:else}{percent}<span>%</span>{/if}</strong>
  </div>
{/snippet}

<div class="overview">
  <section class="card platform">
    <div class="device"><Device /></div>
    <h2><Router/>Платформа</h2>
    {#if platform}
      <div class="model">{platform.model}</div>
      <div class="board">{platform.board} <span>·</span> OpenWrt {platform.openwrt}</div>
    {:else}
      <div class="model">{display(system.platform)}</div>
    {/if}
    <div class="uptime"><Clock3 size={16}/> Аптайм <strong>{display(system.uptime_seconds, uptime)}</strong></div>
  </section>
  <section class="card metric">
    <h2><Cpu/>Процессор</h2>
    {@render gauge(value(system.cpu_percent))}
    <div>{display(system.cpu_percent, () => platform?.cpu ?? 'Неизвестно')}</div>
  </section>
  <section class="card metric ram">
    <h2><MemoryStick/>Память</h2>
    {@render gauge(memory && Math.round(memory.used_kib * 100 / memory.total_kib))}
    <div>{display(system.memory, m => `${m.used_kib / 1024} из ${m.total_kib / 1024} МиБ`)}</div>
  </section>

  <section class="card panel">
    <div class="panel-top">
      <h2><Box/>Движок nfqws2</h2>
      <span class="badge" class:positive={engine.state === 'running'} class:negative={engine.state === 'stopped'}>
        {engineLabel[engine.state]}
      </span>
    </div>
    <dl>
      <div><dt>Процессы (PID)</dt><dd>{display(engine.processes, ps => ps.map(p => p.pid).join(', ') || 'Нет процессов')}</dd></div>
      <div><dt>Версия nfqws2</dt><dd>{display(engine.version)}</dd></div>
      <div><dt>Версия Lua</dt><dd>{display(engine.lua_version)}</dd></div>
      <div><dt>Активный профиль</dt><dd><code>{profiles?.length === 1 && profiles[0] ? profiles[0] : 'Неизвестно'}</code></dd></div>
    </dl>
  </section>

  <section class="card panel queue">
    <div class="panel-top">
      <h2><Waypoints/>NFQUEUE {firewall.queue}</h2>
      <span class="badge" class:positive={firewall.state === 'present'}>{queueLabel[firewall.state]}</span>
    </div>
    {#if rules?.length}
      <div class="packet-total">
        <strong>{count(total)}</strong> пакетов <code>FORWARD</code>
      </div>
      <div class="bar" aria-hidden="true">
        {#each rules as rule}
          <div class:udp={rule.protocol === 'udp'} style:flex-grow={rule.packets}></div>
        {/each}
      </div>
      <div class="legend">
        {#each rules as rule}
          <span class:udp={rule.protocol === 'udp'}>{rule.protocol.toUpperCase()} <b>{count(rule.packets)}</b></span>
        {/each}
      </div>
    {:else}
      <div class="empty">
        {rules ? 'В FORWARD нет правил для этой очереди.' : `Счётчики неизвестны: ${display(firewall.rules)}.`}
      </div>
    {/if}
    <div class="hint"><Info size={16}/>Счётчики пакетов не подтверждают воспроизведение видео.</div>
  </section>

  <section class="card network">
    <h2><Network/>Сеть и система</h2>
    <div class="network-grid">
      {#each ([
        [EthernetPort, 'LAN-интерфейс', platform?.lan],
        [Globe, 'WAN-интерфейс', platform?.wan],
        [ShieldCheck, 'Firewall', display(firewall.backend, v => `iptables ${v}`)],
        [Layers, 'Прошивка GL.iNet', platform?.firmware],
      ] as const) as item}
        {@const Icon = item[0]}
        <div class="net-item">
          <Icon size={20}/>
          <div><span>{item[1]}</span><strong>{item[2] ?? 'Неизвестно'}</strong></div>
        </div>
      {/each}
    </div>
  </section>
</div>
