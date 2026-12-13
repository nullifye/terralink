<!-- A shared location in a message: coordinates, accuracy, how far from you, and ways to use it. -->
<script lang="ts">
  import { call } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { coordinates } from '../lib/format'
  import type { SharedLocation } from '../lib/types'
  import Icon from './Icon.svelte'
  import MapPin from './MapPin.svelte'
  let { location, label }: { location: SharedLocation; label: string } = $props()

  const coords = $derived(coordinates(location.latitude, location.longitude))
  let fromYou = $state<string | null>(null)
  // Only from a fix this PC already has (no prompt, no waiting).
  $effect(() => {
    call<string | null>('location_from_you', { location }).then((v) => (fromYou = v))
  })
  const detail = $derived([location.accuracyM != null ? `±${location.accuracyM} m` : null, fromYou].filter(Boolean).join(' · '))

  function openMaps() {
    // Windows has retired its Maps app, so this opens Bing Maps in the default browser.
    const { latitude: lat, longitude: lon } = location
    const q = encodeURIComponent(label)
    call('open_url', { url: `https://www.bing.com/maps?cp=${lat}~${lon}&lvl=16&sp=point.${lat}_${lon}_${q}` })
      .catch((e) => (app.lastError = String(e)))
  }
</script>

<div class="loc">
  <div class="top">
    <MapPin size={20} />
    <div>
      <div class="mono selectable coords">{coords}</div>
      {#if detail}<div class="caption secondary">{detail}</div>{/if}
    </div>
  </div>
  <div class="actions">
    <button class="link caption" onclick={openMaps}><Icon name="map" size={14} /> Open in Maps</button>
    <button class="link caption" onclick={() => navigator.clipboard.writeText(coords)}><Icon name="copy" size={14} /> Copy</button>
  </div>
</div>

<style>
  .loc {
    padding: 8px 10px;
    border-radius: var(--radius);
    background: var(--card-secondary);
    border: 1px solid var(--card-stroke);
    color: var(--text);
  }
  .top { display: flex; gap: 8px; align-items: center; }
  .coords { font-size: 13px; }
  .actions { display: flex; gap: 16px; margin-top: 6px; }
  .actions .link { display: inline-flex; align-items: center; gap: 4px; }
</style>
