<!-- A capsule naming the route: Direct (Wi-Fi), Bluetooth, LoRa or the hop count. -->
<script lang="ts">
  import type { PeerInfo } from '../lib/types'
  import { routeColor } from '../lib/format'
  import Icon from './Icon.svelte'
  let { peer, countOnly = false }: { peer: PeerInfo; countOnly?: boolean } = $props()
  const route = $derived(peer.status.route)
  const label = $derived(
    route === 'lora' ? 'LoRa' : peer.hopCount > 1 ? (peer.slowRoute ? `${peer.hopCount} hops via LoRa` : `${peer.hopCount} hops`) : route === 'bluetooth' ? 'Bluetooth' : 'Direct',
  )
  const color = $derived(routeColor(route))
</script>

<span class="pill" style="color:{color};background:color-mix(in srgb, {color} 16%, transparent)" title={label} aria-label={label}>
  {#if countOnly}
    {peer.hopCount}
  {:else if route === 'lora'}
    <Icon name="antenna" size={11} /> LoRa
  {:else if peer.hopCount > 1}
    <Icon name="mesh" size={11} /> {peer.hopCount}
  {:else if route === 'bluetooth'}
    <Icon name="bluetooth" size={11} /> Bluetooth
  {:else}
    <Icon name="wifi" size={11} /> Direct
  {/if}
</span>
