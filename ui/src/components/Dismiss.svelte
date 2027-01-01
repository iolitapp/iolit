<script lang="ts">
  import Icon from '../Icon.svelte';

  let { onclick, label = 'Закрыть уведомление' }: { onclick: () => void; label?: string } = $props();
</script>

<button type="button" class="icon-btn" aria-label={label} title={label} {onclick}>
  <Icon name="close" size={14} />
</button>
