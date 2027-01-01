<script lang="ts">
  import { app } from '../store.svelte';
</script>

{#if app.canResetDriver}
  <button class="btn sm" disabled={app.busy} onclick={app.resetDriver}>
    {app.pending === 'windivert' ? 'Сбрасываем…' : 'Сбросить WinDivert'}
  </button>
{/if}
