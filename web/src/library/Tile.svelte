<script lang="ts">
  import {Waypoints,Settings2,Globe,AudioLines,Files} from '@lucide/svelte'
  import type {Method} from './model.ts'
  let {method}:{method?:Method}=$props()
  const Icon=$derived(method?.illustration==='segments'?Waypoints:method?.illustration==='window'?Settings2:
    method?.id.startsWith('http')?Globe:method?.transports[0]==='udp'&&method?.transports.length===1?AudioLines:Files)
</script>
<span class="tile" class:aqua={Icon===Files} class:orange={Icon===Globe} class:blue={Icon===Settings2||Icon===AudioLines}><Icon/></span>
