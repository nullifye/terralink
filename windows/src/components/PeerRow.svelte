<!-- A nearby peer in the sidebar: route icon, name and status, unread count in the chat bubble,
     and the call button (the same content as the Mac's PeerRow). -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import type { PeerInfo } from '../lib/types'
  import Battery from './Battery.svelte'
  import HopBadge from './HopBadge.svelte'
  import Icon from './Icon.svelte'
  import MenuFlyout from './MenuFlyout.svelte'
  import ProfileAvatar from './ProfileAvatar.svelte'
  import RouteIcon from './RouteIcon.svelte'
  import SignalBars from './SignalBars.svelte'
  import Sound from './Sound.svelte'
  import TrustBadges from './TrustBadges.svelte'
  let { peer }: { peer: PeerInfo } = $props()

  const known = $derived(app.knownPeer(peer.peerId))
  const unread = $derived(app.unread[peer.peerId] ?? 0)
  const callable = $derived(peer.status.canCall && !app.call)
  let menu = $state<{ x: number; y: number } | null>(null)

  function openCallMenu(e: MouseEvent) {
    e.stopPropagation()
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect()
    menu = { x: r.left, y: r.bottom + 4 }
  }
</script>

<div class="row-icon">
  <ProfileAvatar value={peer.avatar} size={28}>
    <RouteIcon route={peer.status.route} />
  </ProfileAvatar>
  {#if peer.avatar}<span class="route-badge"><RouteIcon route={peer.status.route} size={12} /></span>{/if}
</div>
<div class="text">
  <div class="line">
    <span class="name body-strong">{peer.displayName}</span>
    {#if known?.isTrusted}<span class="trusted" title="Trusted peer"><Icon name="shieldCheck" size={14} label="Trusted peer" /></span>{/if}
    {#if peer.hopCount > 1 && peer.status.route !== 'lora'}<HopBadge {peer} countOnly />{/if}
    <SignalBars bars={peer.signalBars} title={peer.status.routeQuality} />
    <Battery percent={peer.batteryPercent} charging={peer.batteryCharging} level={peer.status.batteryLevel} label={peer.status.batteryLabel} />
    <Sound mode={peer.soundMode} quiet={peer.status.isQuiet} label={peer.status.soundLabel} />
  </div>
  <div class="caption secondary ellipsis">{peer.status.subtitle}</div>
</div>
{#if known?.hasRequest && !known.isTrusted}<TrustBadges record={known} />{/if}
<span class="bubble" title={unread > 0 ? `Message · ${unread} unread` : 'Message'}>
  <Icon name="chat" size={20} />
  {#if unread > 0}
    {@const t = unread > 99 ? '99+' : `${unread}`}
    <span class="count" style="font-size:{t.length > 2 ? 7 : t.length === 2 ? 9 : 10}px">{t}</span>
  {/if}
</span>
<button class="subtle square call" disabled={!callable} title={peer.status.callHint} aria-label="Call" onclick={openCallMenu}
  oncontextmenu={(e) => e.stopPropagation()}>
  <Icon name="call" size={16} />
</button>
{#if menu}
  <MenuFlyout x={menu.x} y={menu.y} onclose={() => (menu = null)} items={[
    { label: 'Voice call (full duplex)', icon: 'call', action: () => app.placeCall(peer.peerId, 'fullDuplex') },
    { label: 'Walkie-talkie (push-to-talk)', icon: 'walkie', action: () => app.placeCall(peer.peerId, 'pushToTalk') },
  ]} />
{/if}

<style>
  .row-icon { position: relative; min-width: 20px; display: flex; justify-content: center; }
  /* With a profile icon, the route shows as a small badge on its corner. */
  .route-badge {
    position: absolute;
    right: -4px;
    bottom: -3px;
    display: grid;
    place-items: center;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: var(--solid-bg);
  }
  .text { flex: 1; min-width: 0; }
  .line { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .trusted { color: var(--success); display: inline-flex; }
  .ellipsis { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .bubble { position: relative; display: inline-flex; color: var(--accent); }
  .count {
    position: absolute;
    inset: 0 0 3px;
    display: grid;
    place-items: center;
    color: var(--on-accent);
    font-weight: 700;
  }
  .call { color: var(--accent-text); }
  .call:disabled { color: var(--text-disabled); }
</style>
