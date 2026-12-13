<!-- Settings page, laid out like Windows Settings: a card per setting, the control on the right. -->
<script lang="ts">
  import { app, beaconLabel, type BeaconMode } from '../lib/app.svelte'
  import { call } from '../lib/api'
  import Icon, { type IconName } from './Icon.svelte'
  import ToggleSwitch from './ToggleSwitch.svelte'

  let name = $state(app.displayName)
  let saved = $state(false)
  const changed = $derived(name.trim() !== '' && name.trim() !== app.displayName.trim())

  async function rename() {
    if (!changed) return
    if (await app.rename(name)) {
      saved = true
      setTimeout(() => (saved = false), 2000)
    }
  }

  const network = $derived([app.connectivity.mode, app.connectivity.address].filter(Boolean).join(' · '))
  const modes: BeaconMode[] = ['emergency', 'eco']
</script>

{#snippet card(icon: IconName, title: string, description: string, control: import('svelte').Snippet)}
  <div class="card setting">
    <span class="lead"><Icon name={icon} size={20} /></span>
    <div class="text">
      <div>{title}</div>
      {#if description}<div class="caption secondary">{description}</div>{/if}
    </div>
    <div class="control">{@render control()}</div>
  </div>
{/snippet}

<div class="page scroll">
  <h1 class="title">Settings</h1>

  <h2 class="body-strong">Identity</h2>
  {#snippet nameControl()}
    <input class="textbox name" bind:value={name} maxlength="48" onkeydown={(e) => e.key === 'Enter' && rename()} />
    <button class="btn accent" disabled={!changed} onclick={rename}>{saved ? 'Saved' : 'Rename'}</button>
  {/snippet}
  {@render card('person', 'Display name', 'Nearby devices see the new name within a few seconds.', nameControl)}

  {#snippet idControl()}
    <span class="mono selectable caption ellipsis id">{app.identity?.peerId ?? '—'}</span>
    <button class="btn subtle icon-btn" title="Copy" disabled={!app.identity} onclick={() => navigator.clipboard.writeText(app.identity?.peerId ?? '')}>
      <Icon name="copy" size={16} />
    </button>
  {/snippet}
  {@render card('shield', 'Peer ID', 'Your identity is a key generated on this PC.', idControl)}

  <h2 class="body-strong">Discovery</h2>
  {#snippet beaconControl()}
    <select class="combo" value={app.beaconMode} onchange={(e) => app.setBeaconMode(e.currentTarget.value as BeaconMode)}>
      {#each modes as m}<option value={m}>{beaconLabel(m)}</option>{/each}
    </select>
  {/snippet}
  {@render card('radar', 'Beacon interval', 'Emergency mode finds peers fastest; Eco mode saves battery.', beaconControl)}

  <h2 class="body-strong">Privacy</h2>
  {#snippet trustedControl()}
    <ToggleSwitch checked={app.trustedOnly} disabled={!app.running} showState label="Trusted Peers Only" onchange={(v) => app.setTrustedOnly(v)} />
  {/snippet}
  {@render card('shieldCheck', 'Trusted Peers Only',
    "Strangers' messages arrive silently as requests and their calls are declined. Emergency broadcasts still reach you unless the sender is blocked.",
    trustedControl)}
  {#snippet receiptsControl()}
    <ToggleSwitch checked={app.readReceipts} disabled={!app.running} showState label="Read receipts" onchange={(v) => app.setReadReceipts(v)} />
  {/snippet}
  {@render card('check', 'Read receipts',
    'Tells the sender when you have read their direct message (blue ticks). Works with TerraLink 0.5.3 or later.',
    receiptsControl)}

  <h2 class="body-strong">Network</h2>
  {#snippet netControl()}<span class="secondary selectable">{network}</span>{/snippet}
  {@render card('wifi', 'Connection', 'TerraLink works on Wi-Fi, Ethernet, a mobile hotspot or Wi-Fi Direct. No internet needed.', netControl)}
  {#snippet portControl()}<span class="mono secondary selectable">{app.identity?.listenPort ?? 45001}</span>{/snippet}
  {@render card('antenna', 'Listen port', 'Allow TerraLink on Private networks when Windows Firewall asks.', portControl)}
  {#snippet locControl()}
    <button class="btn" onclick={() => call('open_url', { url: 'ms-settings:privacy-location' })}>Open</button>
  {/snippet}
  {@render card('location', 'Location', 'Needed to share your location in the Emergency Channel. Turn on "Let desktop apps access your location".', locControl)}

  <h2 class="body-strong">About</h2>
  {#snippet aboutControl()}<span class="mono secondary">{app.version}</span>{/snippet}
  {@render card('info', 'TerraLink', 'Off-grid messaging and voice. No internet, no accounts.', aboutControl)}
  {#snippet linkControl()}
    <button class="btn" onclick={() => call('open_url', { url: 'https://github.com/nullifye/terralink/releases' })}>Releases</button>
  {/snippet}
  {@render card('history', 'Updates', 'New versions are published on GitHub.', linkControl)}
</div>

<style>
  .page {
    height: 100%;
    overflow-y: auto;
    padding: 28px 40px 40px;
    box-sizing: border-box;
  }
  .page > :global(*) { max-width: 1000px; }
  .title { margin: 0 0 20px; }
  h2 { margin: 24px 0 8px 2px; font-size: 14px; line-height: 20px; }
  .setting {
    display: flex;
    align-items: center;
    gap: 16px;
    min-height: 68px;
    padding: 12px 16px;
    margin-bottom: 4px;
    box-sizing: border-box;
  }
  .lead { color: var(--text); flex: none; display: grid; place-items: center; width: 24px; }
  .text { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .control { display: flex; align-items: center; gap: 8px; flex: none; max-width: 50%; }
  .name { width: 220px; }
  .id { max-width: 260px; }
  .icon-btn { padding: 6px; }
</style>
