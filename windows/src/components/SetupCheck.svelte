<!-- What TerraLink needs on this PC, what is ready, and a button to fix each thing that isn't
     (the Mac's SetupCheckView). Shown the first time the radio starts, and from Settings. -->
<script lang="ts">
  import { call } from '../lib/api'
  import { alerts } from '../lib/alerts.svelte'
  import { app } from '../lib/app.svelte'
  import type { SetupStatus } from '../lib/types'
  import Dialog from './Dialog.svelte'
  import Icon from './Icon.svelte'

  let s = $state<SetupStatus | null>(null)

  $effect(() => {
    const load = async () => (s = await call<SetupStatus>('setup_status'))
    load()
    const t = setInterval(load, 3000)
    return () => clearInterval(t)
  })

  type Row = { title: string; ready: boolean; optional: boolean; detail: string; fix?: [string, string | (() => void)] }

  const rows = $derived.by((): Row[] => {
    if (!s) return []
    const b = s.bluetooth
    const fw: Record<SetupStatus['firewall'], [boolean, string]> = {
      allowed: [true, 'Nearby devices can reach this PC on Private networks.'],
      off: [true, 'Windows Firewall is off for Private networks.'],
      missing: [false, 'When Windows asks, allow TerraLink on Private networks. Until then other devices may not reach this PC.'],
      blocked: [false, 'Windows Firewall blocks TerraLink: other devices can\'t reach this PC. Allow it on Private networks.'],
      unknown: [true, 'Allow TerraLink on Private networks if Windows asks.'],
    }
    return [
      {
        title: 'Network',
        ready: !!s.network.address,
        optional: true,
        detail: s.network.address
          ? `${s.network.mode} · ${s.network.address}`
          : b.links
            ? 'No Wi-Fi or LAN: messages and calls go over Bluetooth only, to phones and Macs nearby.'
            : 'No Wi-Fi or LAN: join the same Wi-Fi, a phone\'s hotspot, or turn on Mobile hotspot here.',
        fix: ['Open network settings', 'ms-settings:network-status'],
      },
      {
        title: 'Windows Firewall',
        ready: fw[s.firewall][0],
        optional: false,
        detail: fw[s.firewall][1],
        fix: ['Open firewall settings', 'windowsdefender://network'],
      },
      {
        title: 'Bluetooth',
        ready: b.available && b.on,
        optional: true,
        detail: !b.available
          ? 'No Bluetooth LE on this PC: devices are found and reached over the network only.'
          : !b.on
            ? 'Bluetooth is off: turn it on to find nearby devices, message them without Wi-Fi and use a LoRa radio.'
            : b.listenOnly
              ? 'Finds nearby devices. This PC\'s Bluetooth can\'t announce it, so messages need Wi-Fi or a LAN.'
              : b.links
                ? 'Finds nearby devices, and carries messages and calls to phones and Macs without Wi-Fi.'
                : 'Finds nearby devices and lets them find this PC.',
        fix: ['Open Bluetooth settings', 'ms-settings:bluetooth'],
      },
      {
        title: 'Microphone',
        ready: s.microphone,
        optional: true,
        detail: s.microphone ? 'Voice calls and walkie-talkie work.' : 'Needed only for voice calls: turn on "Let desktop apps access your microphone".',
        fix: ['Open microphone settings', 'ms-settings:privacy-microphone'],
      },
      {
        title: 'Notifications',
        ready: s.notifications,
        optional: false,
        detail: s.notifications
          ? 'Messages and calls alert you while TerraLink is in the tray.'
          : 'Without them you miss messages and calls while TerraLink is in the tray.',
        fix: ['Open notification settings', 'ms-settings:notifications'],
      },
      {
        title: 'Location',
        ready: s.location,
        optional: true,
        detail: s.location ? 'You can share your location in the Emergency Channel.' : 'Needed only to share your location: turn on "Let desktop apps access your location".',
        fix: ['Open location settings', 'ms-settings:privacy-location'],
      },
      {
        title: 'Loud alerts',
        ready: alerts.loud,
        optional: true,
        detail: alerts.loud
          ? 'People you trust can make this PC sound, even when it is muted. Not while it is asleep.'
          : 'Off: Ring and SOS from people you trust arrive as ordinary notifications.',
        fix: ['Turn on', () => alerts.setLoud(true)],
      },
    ]
  })

  const fix = (how: string | (() => void)) => (typeof how === 'string' ? call('open_url', { url: how }) : how())

  const allReady = $derived(rows.length > 0 && rows.every((r) => r.ready))
</script>

<Dialog title="Setup check" width={560} onclose={() => (app.showSetupCheck = false)}>
  <p class="secondary lead">
    {!s ? 'Checking…' : allReady ? 'Everything TerraLink needs is ready.' : 'TerraLink works now; these make it work better.'}
  </p>
  <div class="card list">
    {#each rows as r (r.title)}
      <div class="row">
        <span class="state" style="color:{r.ready ? 'var(--success)' : r.optional ? 'var(--text-3)' : 'var(--caution)'}">
          <Icon name={r.ready ? 'check' : r.optional ? 'info' : 'warning'} size={20} />
        </span>
        <div class="text">
          <div class="body-strong">{r.title}</div>
          <div class="caption secondary">{r.detail}</div>
        </div>
        {#if !r.ready && r.fix}
          <button class="btn" onclick={() => fix(r.fix![1])}>{r.fix[0]}</button>
        {/if}
      </div>
    {/each}
  </div>
  {#snippet footer()}
    <button class="btn accent" onclick={() => (app.showSetupCheck = false)}>Done</button>
  {/snippet}
</Dialog>

<style>
  .lead { margin: 0 0 14px; }
  .list { overflow: hidden; }
  .row { display: flex; align-items: center; gap: 12px; padding: 12px 14px; }
  .row + .row { border-top: 1px solid var(--divider); }
  .state { flex: none; display: grid; }
  .text { flex: 1; min-width: 0; }
  .btn { flex: none; }
</style>
