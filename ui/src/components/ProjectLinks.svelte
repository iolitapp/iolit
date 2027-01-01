<script lang="ts">
  import { api, tauri } from '../api';
  import { app } from '../store.svelte';

  let { compact = false }: { compact?: boolean } = $props();

  const links = [
    {
      name: 'GitHub',
      url: 'https://github.com/iolitapp/iolit',
      title: 'GitHub · iolitapp/iolit',
      path: 'M12 .5a11.8 11.8 0 0 0-3.73 23c.6.1.82-.25.82-.57v-2.2c-3.34.72-4.04-1.42-4.04-1.42-.54-1.4-1.32-1.76-1.32-1.76-1.1-.73.08-.72.08-.72 1.2.08 1.84 1.23 1.84 1.23 1.07 1.84 2.82 1.3 3.5.99.11-.78.42-1.3.76-1.61-2.66-.3-5.45-1.33-5.45-5.91 0-1.32.47-2.4 1.24-3.23-.13-.3-.54-1.52.12-3.17 0 0 1.01-.32 3.3 1.23a11.53 11.53 0 0 1 6 0c2.29-1.55 3.3-1.23 3.3-1.23.65 1.65.24 2.87.12 3.17a4.67 4.67 0 0 1 1.23 3.23c0 4.6-2.8 5.6-5.47 5.9.44.38.82 1.11.82 2.25v3.25c0 .32.22.68.83.57A11.8 11.8 0 0 0 12 .5Z',
    },
    {
      name: 'Telegram',
      url: 'https://t.me/iolitdev',
      title: 'Telegram · @iolitdev',
      path: 'M21.7 3.2c.9-.3 1.6.2 1.3 1.9l-3.4 15.7c-.2 1.1-.9 1.3-1.9.8l-5.3-3.9-2.6 2.5c-.3.3-.5.5-1 .5l.4-5.5L19.1 6.3c.4-.4-.1-.6-.6-.3L6.2 13.8 1 12.2c-1.1-.4-1.1-1.2.3-1.7Z',
    },
  ];

  async function openLink(url: string) {
    try {
      await api('open_project_link', { url });
    } catch (e) {
      app.error = String(e);
    }
  }
</script>

<div class="project-links" class:compact>
  {#each links as link}
    {#snippet content()}
      <svg width={compact ? 17 : 15} height={compact ? 17 : 15} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
        <path d={link.path} />
      </svg>
      <span class:sr-only={compact}>{link.name}</span>
    {/snippet}
    {#if tauri}
      <button type="button" class="btn sm ghost" title={link.title} onclick={() => openLink(link.url)}>
        {@render content()}
      </button>
    {:else}
      <a class="btn sm ghost" title={link.title} href={link.url} target="_blank" rel="noopener noreferrer">
        {@render content()}
      </a>
    {/if}
  {/each}
</div>

<style>
  .project-links {
    display: flex;
    gap: 4px;
  }
  .project-links .btn {
    gap: 6px;
    padding: 0 8px;
    text-decoration: none;
  }
  .compact .btn {
    width: 28px;
    padding: 0;
  }
  .project-links svg {
    color: inherit;
  }
</style>
