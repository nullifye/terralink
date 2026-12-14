<!-- A device seen before that isn't nearby now, with its last known battery and ringer. -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import type { KnownPeer } from '../lib/types'
  import Battery from './Battery.svelte'
  import Icon from './Icon.svelte'
  import ProfileAvatar from './ProfileAvatar.svelte'
  import Sound from './Sound.svelte'
  import TrustBadges from './TrustBadges.svelte'
  let { record }: { record: KnownPeer } = $props()
  const unread = $derived(app.unread[record.peerId] ?? 0)
  const name = $derived(record.displayName || `Peer ${record.peerId.slice(0, 6)}`)
  const seen = $derived(`~${record.lastSeenLabel.charAt(0).toLowerCase()}${record.lastSeenLabel.slice(1)}${record.connectionCount > 1 ? ` · ${record.connectionCount}×` : ''}`)
  const level = $derived(record.batteryCharging ? 'charging' : record.batteryPercent <= 15 ? 'critical' : record.batteryPercent <= 30 ? 'low' : 'normal')
</script>

<div class="row-icon" style="color:{record.isBlocked ? 'var(--critical)' : record.isTrusted ? 'var(--success)' : 'var(--text-2)'}">
  <!-- Not nearby: its profile icon, faded (a blocked device keeps the block mark). -->
  <ProfileAvatar value={record.isBlocked ? 0 : record.avatar} size={28}>
    <Icon name={record.isBlocked ? 'block' : 'history'} size={18} />
  </ProfileAvatar>
</div>
<div class="text">
  <div class="line">
    <span class="name body-strong">{name}</span>
    <TrustBadges {record} />
  </div>
  <div class="line caption secondary">
    <span class="ellipsis">{seen}</span>
    <Battery percent={record.batteryPercent} charging={record.batteryCharging} level={level} />
    {#if record.soundMode !== 'unknown'}
      <Sound mode={record.soundMode} quiet={record.soundMode !== 'sound' || record.volumePercent === 0} />
    {/if}
  </div>
</div>
{#if unread > 0}<span class="info-badge">{unread}</span>{/if}

<style>
  .row-icon { min-width: 20px; display: flex; justify-content: center; }
  .row-icon :global(.avatar) { opacity: 0.6; }
  .text { flex: 1; min-width: 0; }
  .line { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .name, .ellipsis { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
</style>
