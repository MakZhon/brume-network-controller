<script lang="ts">
  import { Activity, AudioLines, CodeXml, Globe, Headset, PanelsTopLeft, Radio, Video } from '@lucide/svelte'
  let { name }: { name: string } = $props()
  const icons = new Map([
    ['network', Globe], ['web', PanelsTopLeft], ['api', CodeXml], ['video', Video],
    ['gateway', Radio], ['voice_signaling', Headset], ['voice_media', AudioLines],
  ])
  const Icon = $derived(icons.get(name) ?? Activity)
</script>

<Icon size={17}/>
