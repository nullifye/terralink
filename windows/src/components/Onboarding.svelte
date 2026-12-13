<!-- First run: pick a display name and start the radio (the Mac's OnboardingView). -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import Icon from './Icon.svelte'
  let name = $state(app.displayName)
  let starting = $state(false)

  async function start() {
    if (!name.trim() || starting) return
    starting = true
    app.displayName = name.trim().slice(0, 48)
    await app.start()
    starting = false
  }
</script>

<div class="wrap">
  <div class="card panel">
    <span class="glyph"><Icon name="antenna" size={48} /></span>
    <h1 class="title">TerraLink</h1>
    <p class="secondary">
      Off-grid messaging and voice over local Wi-Fi, hotspots and Wi-Fi Direct.<br />
      No internet, no accounts — your identity is a key generated on this PC.
    </p>
    <!-- svelte-ignore a11y_autofocus -->
    <input class="textbox" placeholder="Display name" maxlength="48" bind:value={name} autofocus
      onkeydown={(e) => e.key === 'Enter' && start()} />
    <button class="btn accent" disabled={!name.trim() || starting} onclick={start}>
      {starting ? 'Starting…' : 'Start Radio'}
    </button>
    {#if app.lastError}<p class="error caption">{app.lastError}</p>{/if}
    <p class="caption tertiary">When Windows Firewall asks, allow TerraLink on Private networks so nearby devices can reach this PC.</p>
  </div>
</div>

<style>
  .wrap { height: 100%; display: grid; place-items: center; padding: 32px; }
  .panel {
    width: 480px;
    padding: 40px 40px 28px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 14px;
    text-align: center;
  }
  .glyph { color: var(--accent-text); }
  h1 { margin: 0; }
  p { margin: 0; }
  .textbox { width: 280px; margin-top: 6px; }
  .btn { min-width: 140px; }
  .error { color: var(--critical); }
</style>
