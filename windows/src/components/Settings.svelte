<!-- Settings page, laid out like Windows Settings: a card per setting, the control on the right. -->
<script lang="ts">
  import { alerts } from '../lib/alerts.svelte'
  import { app, beaconLabel, type BeaconMode } from '../lib/app.svelte'
  import { call } from '../lib/api'
  import { releaseOf, statusText, updater } from '../lib/updater.svelte'
  import { AVATAR_COLORS, AVATAR_ICONS, avatarParts, avatarValue } from '../lib/avatars'
  import ProfileGlyph from './ProfileGlyph.svelte'
  import Icon, { type IconName } from './Icon.svelte'
  import ProfileAvatar from './ProfileAvatar.svelte'
  import ToggleSwitch from './ToggleSwitch.svelte'

  let name = $state(app.displayName)
  /** "Open at login": read from Windows, which keeps it. */
  let atLogin = $state(false)
  call<boolean>('login_get').then((on) => (atLogin = on)).catch(() => {})
  async function setAtLogin(on: boolean) {
    try {
      atLogin = await call<boolean>('login_set', { on })
    } catch (e) {
      app.lastError = String(e)
      atLogin = await call<boolean>('login_get').catch(() => !on)
    }
  }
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

  // Radio, pinned-site and mailbox status come from the core; refresh them while this page shows.
  $effect(() => {
    const refresh = () => {
      app.refreshLongRange()
      app.refreshMailbox()
    }
    refresh()
    const t = setInterval(refresh, 2000)
    return () => clearInterval(t)
  })

  // ---- Profile icon ----
  const picked = $derived(avatarParts(app.avatar))
  const choose = (icon: number, color: number) => app.setAvatar(avatarValue(icon, color))

  // ---- Mailbox ----
  const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`
  const mailboxLine = $derived.by(() => {
    const m = app.mailbox
    if (!m?.enabled || m.messages === 0) return ''
    const kb = Math.max(1, Math.round(m.bytes / 1024))
    return `Holding ${plural(m.messages, 'message', 'messages')} for ${plural(m.recipients, 'person', 'people')} (${kb.toLocaleString()} KB)`
  })

  const radio = $derived(app.radios[0])
  const loraLine = $derived.by(() => {
    const l = app.lora
    switch (l.phase) {
      case 'none': return l.detail || 'Not connected'
      case 'connecting': return l.detail || 'Connecting…'
      case 'waiting': return l.detail || 'Reconnecting…'
      case 'connected': {
        if (!radio?.ready) return 'Connected · setting up'
        const n = radio.loraPeers
        return `Connected · ${n} TerraLink ${n === 1 ? 'peer' : 'peers'} via LoRa` + (radio.queued > 0 ? ` · ${radio.queued} waiting for airtime` : '')
      }
    }
  })

  const btLine = $derived.by(() => {
    const b = app.bluetooth
    if (!b?.available) return 'No Bluetooth LE on this PC'
    if (!b.on) return 'Bluetooth is off'
    if (b.advertising && b.links) return 'Finding nearby devices; without Wi-Fi, messages go over Bluetooth'
    if (b.advertising) return 'Finding nearby devices; they can find this PC'
    if (b.listenOnly) return 'Finding nearby devices (this PC\'s Bluetooth can\'t announce it, so messages need a network)'
    return b.scanning ? 'Finding nearby devices' : 'Starts with the radio'
  })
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

  <div class="card group">
    <div class="setting flat">
      <span class="lead">
        <ProfileAvatar value={app.avatar} size={24}><Icon name="person" size={20} /></ProfileAvatar>
      </span>
      <div class="text">
        <div>Profile icon</div>
        <div class="caption secondary">Nearby devices show it next to your name (TerraLink 0.8.0 or later).</div>
      </div>
      <div class="control">
        <button class="btn" disabled={!app.running || !app.avatar} onclick={() => app.setAvatar(0)}>None</button>
      </div>
    </div>
    <div class="picker">
      <div class="icons" role="radiogroup" aria-label="Icon">
        {#each AVATAR_ICONS as ic, i}
          {@const on = picked?.icon === i}
          <button class="pick" class:on role="radio" aria-checked={on} aria-label={ic.label} title={ic.label} disabled={!app.running}
            style={on ? `background:${AVATAR_COLORS[picked!.color].color}` : ''} onclick={() => choose(i, picked?.color ?? 0)}>
            <ProfileGlyph icon={i} size={18} />
          </button>
        {/each}
      </div>
      <div class="swatches" role="radiogroup" aria-label="Colour">
        {#each AVATAR_COLORS as c, i}
          {@const on = picked?.color === i}
          <button class="swatch" class:on role="radio" aria-checked={on} aria-label={c.label} title={c.label} disabled={!app.running}
            style="background:{c.color}" onclick={() => choose(picked?.icon ?? 0, i)}></button>
        {/each}
      </div>
    </div>
  </div>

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
    'Tells the sender when you have read their message, in direct chats and groups. Groups need TerraLink 1.3.0 or later.',
    receiptsControl)}
  {#snippet loudControl()}
    <ToggleSwitch checked={alerts.loud} disabled={!app.running} showState label="Loud alerts from trusted people" onchange={(v) => alerts.setLoud(v)} />
  {/snippet}
  {@render card('bellRing', 'Loud alerts from trusted people',
    'Ring and SOS sound at full volume, even on silent. When off, they arrive as ordinary notifications.',
    loudControl)}

  <div class="card group">
    <div class="setting flat">
      <span class="lead"><Icon name="mailbox" size={20} /></span>
      <div class="text">
        <div>Hold messages for others</div>
        <div class="caption secondary">
          When this device can reach someone whose messages are waiting for a person who is away, it keeps those
          messages sealed (up to 8 MB, for 7 days) and hands them over when that person is back. It also carries
          messages of groups it isn't in, for a day. It can't read any of them.
        </div>
        {#if mailboxLine}<div class="caption usage">{mailboxLine}</div>{/if}
      </div>
      <div class="control">
        <ToggleSwitch checked={app.mailbox?.enabled ?? true} disabled={!app.running || !app.mailbox} showState
          label="Hold messages for others" onchange={(v) => app.setMailboxEnabled(v)} />
      </div>
    </div>
  </div>

  <h2 class="body-strong">Network</h2>
  {#snippet netControl()}<span class="secondary selectable">{network}</span>{/snippet}
  {@render card('wifi', 'Connection', 'TerraLink works on Wi-Fi, Ethernet, a mobile hotspot or Wi-Fi Direct. No internet needed.', netControl)}
  {#snippet portControl()}<span class="mono secondary selectable">{app.identity?.listenPort ?? 45001}</span>{/snippet}
  {@render card('antenna', 'Listen port', 'Allow TerraLink on Private networks when Windows Firewall asks.', portControl)}
  {#snippet locControl()}
    <button class="btn" onclick={() => call('open_url', { url: 'ms-settings:privacy-location' })}>Open</button>
  {/snippet}
  {@render card('location', 'Location', 'Needed to share your location in the Emergency Channel. Turn on "Let desktop apps access your location".', locControl)}

  <h2 class="body-strong">Long range</h2>
  <div class="card group">
    <div class="setting flat">
      <span class="lead" style="color:{radio?.ready ? 'var(--route-lora)' : 'var(--text)'}"><Icon name="antenna" size={20} /></span>
      <div class="text">
        <div>{app.lora.phase !== 'none' && app.lora.name ? app.lora.name : 'LoRa radio'}</div>
        <div class="caption" style="color:{app.lora.phase === 'none' && app.lora.detail ? 'var(--caution)' : 'var(--text-2)'}">
          {app.running ? loraLine : 'Start TerraLink to use a LoRa radio'}
        </div>
      </div>
      <div class="control">
        {#if app.lora.phase === 'none'}
          <button class="btn" disabled={!app.running || app.lora.scanning} onclick={() => call('lora_scan')}>
            {app.lora.scanning ? 'Looking…' : 'Find radios'}
          </button>
        {:else}
          <button class="btn" onclick={() => call('lora_forget')}>Forget</button>
        {/if}
      </div>
    </div>
    {#if app.lora.phase === 'none'}
      {#each app.lora.found as f (f.address)}
        <div class="setting flat sub">
          <span class="lead" style="color:var(--route-lora)"><Icon name="antenna" size={16} /></span>
          <div class="text"><div>{f.name}</div><div class="caption secondary">{f.rssi} dBm</div></div>
          <div class="control"><button class="btn" onclick={() => call('lora_connect', { address: f.address, name: f.name })}>Connect</button></div>
        </div>
      {/each}
    {/if}
  </div>
  <p class="note caption secondary">
    A LoRa board running the open Meshtastic firmware reaches 2–10 km per hop. Give every radio the same private channel
    (its own key) in the Meshtastic app first. LoRa carries short, encrypted text only, slowly: voice needs Wi-Fi or Bluetooth.
  </p>

  <div class="card group">
    <div class="setting flat">
      <span class="lead"><Icon name="mesh" size={20} /></span>
      <div class="text">
        <div>Pinned sites</div>
        <div class="caption secondary">{app.pinned.length ? `${app.pinned.length} kept connected` : 'None'}</div>
      </div>
      <div class="control"><button class="btn" disabled={!app.running} onclick={() => (app.showPinSite = true)}>Pin a site…</button></div>
    </div>
    {#each app.pinned as site (`${site.address}:${site.port}`)}
      {@const status = !site.connected ? 'Not answering' : site.peerName && site.peerName !== site.label ? `Connected to ${site.peerName}` : 'Connected'}
      <div class="setting flat sub">
        <span class="lead"><span class="dot" style="background:{site.connected ? 'var(--success)' : 'var(--caution)'}"></span></span>
        <div class="text">
          <div>{site.label || 'Site'} <span class="mono caption secondary">{site.address}:{site.port}</span></div>
          <div class="caption" style="color:{site.connected ? 'var(--success)' : 'var(--caution)'}">{status}</div>
        </div>
        <div class="control"><button class="btn" onclick={() => app.unpinSite(site)}>Remove</button></div>
      </div>
    {/each}
  </div>
  <p class="note caption secondary">
    TerraLink keeps re-dialling pinned addresses. Use it for an always-on device at another site that a routed
    point-to-point Wi-Fi link reaches; pin each other on both sides. Bridged links need nothing.
  </p>

  {#snippet btControl()}<span class="secondary caption">{app.bluetooth?.on ? 'On' : 'Off'}</span>{/snippet}
  {@render card('bluetooth', 'Bluetooth beacon', btLine, btControl)}

  <h2 class="body-strong">Startup</h2>
  {#snippet loginControl()}
    <ToggleSwitch checked={atLogin} showState label="Open at login" onchange={setAtLogin} />
  {/snippet}
  {@render card('laptop', 'Open at login', 'Starts with Windows and waits in the tray, so messages arrive without opening TerraLink.', loginControl)}

  <h2 class="body-strong">Updates</h2>
  {#snippet updateControl()}
    {#if releaseOf(updater.state)}
      <button class="btn accent" onclick={() => (updater.showDialog = true)}>{updater.state.kind === 'downloaded' ? 'Install…' : 'Update…'}</button>
    {:else}
      <button class="btn" disabled={updater.state.kind === 'checking'} onclick={() => { updater.check(); updater.showDialog = true }}>Check now</button>
    {/if}
  {/snippet}
  {@render card('history', `TerraLink ${app.version}`, statusText(updater.state), updateControl)}
  {#snippet autoControl()}
    <ToggleSwitch checked={updater.autoCheck} showState label="Check for updates automatically" onchange={(v) => updater.setAutoCheck(v)} />
  {/snippet}
  {@render card('clock', 'Check automatically',
    'Updates come from github.com/nullifye/terralink releases and need internet. Checking sends GitHub a plain request; nothing about you or your peers.',
    autoControl)}

  <h2 class="body-strong">Troubleshooting</h2>
  {#snippet setupControl()}<button class="btn" onclick={() => (app.showSetupCheck = true)}>Open</button>{/snippet}
  {@render card('check', 'Setup check', 'What TerraLink needs on this PC, and how to fix what isn\'t ready.', setupControl)}
  {#snippet diagControl()}<button class="btn" disabled={!app.running} onclick={() => (app.showDiagnostics = true)}>Open</button>{/snippet}
  {@render card('info', 'Diagnostics', 'Every peer\'s route, recently lost peers and link trouble, with a report to copy.', diagControl)}

  <h2 class="body-strong">About</h2>
  {#snippet aboutControl()}<span class="mono secondary">{app.version}</span>{/snippet}
  {@render card('info', 'TerraLink', 'Off-grid messaging and voice. No internet, no accounts.', aboutControl)}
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
  .group { margin-bottom: 4px; overflow: hidden; }
  .setting.flat { margin: 0; border: 0; border-radius: 0; background: transparent; box-shadow: none; }
  .setting.sub { min-height: 52px; padding-left: 56px; border-top: 1px solid var(--divider); }
  .note { margin: 4px 2px 12px; }
  .dot { width: 8px; height: 8px; border-radius: 50%; display: inline-block; }
  .id { max-width: 260px; }
  .icon-btn { padding: 6px; }
  .usage { margin-top: 4px; color: var(--text); }
  .picker {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: 16px 32px;
    padding: 12px 16px 16px 56px;
    border-top: 1px solid var(--divider);
  }
  .icons { display: grid; grid-template-columns: repeat(8, 36px); gap: 6px; }
  .pick {
    display: grid;
    place-items: center;
    width: 36px;
    height: 36px;
    padding: 0;
    border: 1px solid var(--control-stroke);
    border-radius: 50%;
    background: var(--control);
    color: var(--text);
  }
  .pick:hover:not(:disabled):not(.on) { background: var(--control-hover); }
  .pick.on { border-color: transparent; color: #fff; box-shadow: 0 0 0 2px var(--solid-bg), 0 0 0 4px var(--text); }
  .swatches { display: grid; grid-template-columns: repeat(5, 28px); gap: 8px; }
  .swatch {
    width: 28px;
    height: 28px;
    padding: 0;
    border: 0;
    border-radius: 50%;
  }
  .swatch.on { box-shadow: 0 0 0 2px var(--solid-bg), 0 0 0 4px var(--text); }
  .pick:disabled, .swatch:disabled { opacity: 0.45; }
  .pick:focus-visible, .swatch:focus-visible { outline: 2px solid var(--text); outline-offset: 2px; }
</style>
