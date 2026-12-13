<!-- "Request", trusted shield and "Blocked". -->
<script lang="ts">
  import type { KnownPeer } from '../lib/types'
  import Icon from './Icon.svelte'
  let { record }: { record: KnownPeer | undefined } = $props()
</script>

{#if record}
  {#if record.hasRequest && !record.isBlocked && !record.isTrusted}
    <span class="pill" style="color:var(--accent-text);background:color-mix(in srgb, var(--accent) 16%, transparent)">Request</span>
  {/if}
  {#if record.isTrusted}
    <span style="color:var(--success);display:inline-flex" title="Trusted peer"><Icon name="shieldCheck" size={14} label="Trusted peer" /></span>
  {/if}
  {#if record.isBlocked}
    <span class="pill" style="color:var(--critical);background:color-mix(in srgb, var(--critical) 16%, transparent)">Blocked</span>
  {/if}
{/if}
