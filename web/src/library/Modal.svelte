<script lang="ts">
  import {onMount,type Snippet} from 'svelte'
  import {X} from '@lucide/svelte'
  let {title,close,wide=false,children}:{title:string;close:()=>void;wide?:boolean;children:Snippet}=$props()
  let dialog:HTMLDialogElement
  onMount(()=>{
    const previous=document.activeElement
    dialog.showModal()
    return ()=>{
      dialog.close()
      if(previous instanceof HTMLElement && previous.isConnected)previous.focus({preventScroll:true})
    }
  })
</script>
<dialog bind:this={dialog} aria-label={title} class:wide oncancel={e=>{e.preventDefault();close()}}>
  <div class="between dialoghead"><h2>{title}</h2><button class="icon" aria-label="Закрыть" onclick={close}><X/></button></div>
  <div class="pad stack">{@render children()}</div>
</dialog>
