<script lang="ts">
  import { onMount, type Snippet } from 'svelte'
  import { X } from '@lucide/svelte'
  let { heading, close, children }: { heading: string; close: () => void; children: Snippet } = $props()
  let dialog: HTMLDialogElement
  onMount(() => {
    const opener = document.activeElement
    const element = dialog
    element.showModal()
    return () => {
      element.close()
      // Svelte may detach the dialog before native focus restoration runs.
      const target = opener instanceof HTMLElement && opener.isConnected
        ? opener : document.getElementById('availability-title')
      target?.focus({ preventScroll: true })
    }
  })
</script>

<dialog bind:this={dialog} aria-labelledby="modal-heading" oncancel={close}>
  <div class="line">
    <h2 id="modal-heading">{heading}</h2>
    <button class="dismiss" aria-label="Закрыть" onclick={close}><X size={18}/></button>
  </div>
  {@render children()}
</dialog>
