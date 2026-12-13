<!-- Battery glyph and percentage; hidden when the device reports no battery. -->
<script lang="ts">
  import type { BatteryLevel } from '../lib/types'
  import { batteryColor } from '../lib/format'
  import Icon, { type IconName } from './Icon.svelte'
  let { percent, charging, level, label = '', showText = true }:
    { percent: number; charging: boolean; level: BatteryLevel; label?: string; showText?: boolean } = $props()
  const icon = $derived<IconName>(charging ? 'batteryCharge' : percent >= 88 ? 'battery10' : percent >= 63 ? 'battery8' : percent >= 38 ? 'battery5' : percent >= 13 ? 'battery3' : 'battery0')
</script>

{#if percent <= 100}
  <span class="battery caption" style="color:{batteryColor(level)}" title={label}>
    <Icon name={icon} size={14} />{#if showText}{percent}%{/if}
  </span>
{/if}

<style>
  .battery { display: inline-flex; align-items: center; gap: 2px; font-size: 11px; }
</style>
