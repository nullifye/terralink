<!-- Software update: release notes, download progress and "Restart to update" (the Mac's UpdateSheet). -->
<script lang="ts">
  import { call } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { releaseOf, statusText, updater } from '../lib/updater.svelte'
  import Dialog from './Dialog.svelte'
  import Icon from './Icon.svelte'

  const s = $derived(updater.state)
  const release = $derived(releaseOf(s))
  const close = () => (updater.showDialog = false)
</script>

<Dialog width={480} onclose={close}>
  <div class="head">
    <span class="glyph"><Icon name="history" size={32} /></span>
    <div>
      <div class="subtitle">{release ? `TerraLink ${release.version}` : 'Software update'}</div>
      <div class="secondary">{release ? `You have ${app.version}.` : statusText(s)}</div>
    </div>
  </div>

  {#if release?.notes}
    <pre class="notes scroll selectable">{release.notes}</pre>
  {/if}

  {#if s.kind === 'downloading'}
    <div class="progress"><div class="bar" style="width:{Math.round(s.progress * 100)}%"></div></div>
    <div class="caption secondary">{statusText(s)}</div>
  {:else if s.kind === 'downloaded'}
    {#if s.file.installable}
      <p>Ready to install. TerraLink restarts as version {s.release.version}; your messages and settings stay.</p>
    {:else}
      <p>
        The new version is in your Downloads folder ({s.file.path.split(/[\\/]/).pop()}), because TerraLink's own folder
        isn't writable. Quit TerraLink, then replace your TerraLink.exe with it.
      </p>
    {/if}
  {:else if s.kind === 'failed'}
    <p class="failed"><Icon name="warning" size={16} /> {s.message}</p>
  {:else if s.kind === 'upToDate'}
    <p class="secondary">
      TerraLink {app.version} is the latest version{s.latest && s.latest !== app.version ? ` (latest release: ${s.latest})` : ''}.
    </p>
  {/if}

  {#if release?.pageUrl}
    <button class="link caption" onclick={() => call('open_url', { url: release.pageUrl })}>Release page</button>
  {/if}

  {#snippet footer()}
    {#if s.kind === 'available'}
      <button class="btn accent" onclick={() => updater.download()}>Download</button>
      <button class="btn" onclick={() => { updater.dismiss(s.release.version); close() }}>Not now</button>
    {:else if s.kind === 'downloading'}
      <button class="btn accent" onclick={close}>Hide</button>
      <button class="btn" onclick={() => updater.cancel()}>Cancel download</button>
    {:else if s.kind === 'downloaded'}
      {#if s.file.installable}
        <button class="btn accent" onclick={() => updater.install()}>Restart to update</button>
      {/if}
      <button class="btn" onclick={close}>Later</button>
    {:else if s.kind === 'failed'}
      {#if s.release}
        <button class="btn accent" onclick={() => updater.download()}>Retry download</button>
      {:else}
        <button class="btn accent" onclick={() => updater.check()}>Try again</button>
      {/if}
      <button class="btn" onclick={close}>Close</button>
    {:else if s.kind === 'checking'}
      <button class="btn" onclick={close}>Close</button>
    {:else}
      <button class="btn accent" onclick={close}>OK</button>
      <button class="btn" onclick={() => updater.check()}>Check again</button>
    {/if}
  {/snippet}
</Dialog>

<style>
  .head { display: flex; align-items: center; gap: 14px; margin-bottom: 14px; }
  .glyph { color: var(--accent-text); }
  .notes {
    max-height: 180px;
    overflow: auto;
    margin: 0 0 12px;
    padding: 10px 12px;
    border-radius: var(--radius);
    background: var(--card);
    border: 1px solid var(--card-stroke);
    font: 12px/18px var(--font);
    white-space: pre-wrap;
  }
  .progress { height: 4px; border-radius: 2px; background: var(--divider); overflow: hidden; margin: 8px 0 6px; }
  .bar { height: 100%; background: var(--accent); transition: width 0.2s; }
  .failed { display: flex; align-items: center; gap: 6px; color: var(--caution); }
  p { margin: 8px 0; }
</style>
