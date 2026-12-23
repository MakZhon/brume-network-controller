<script lang="ts">
  import type { compare } from './internet'
  let { rows }: { rows: ReturnType<typeof compare>['fields'] } = $props()
</script>

<div class="table-wrap">
  <table>
    <thead><tr><th>Изменения</th><th>Было</th><th>Стало</th></tr></thead>
    <tbody>
      {#each rows as row}
        <tr><th scope="row">{row.field}</th><td>{row.before}</td><td>{row.after}</td></tr>
      {/each}
    </tbody>
  </table>
</div>

<style>
  th, td { padding: 11px 16px 11px 0; font-size: 13px; white-space: normal; min-width: 90px }
  td { min-width: 130px }
</style>
