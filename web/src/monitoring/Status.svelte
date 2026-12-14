<script lang="ts">
  import { RECOVERY_PASSES, type Row } from './contract'
  import { statuses } from './display'
  let { row }: { row: Row } = $props()
</script>

<span class="tag {row.recovery_streak ? 'suspect' : row.status}">
  {row.recovery_streak ? `${row.recovery_streak}/${RECOVERY_PASSES} успешно` : statuses[row.status]}
</span>
