<!-- WinUI InfoBar: severity icon, message, optional actions, close button. -->
<script lang="ts">
  import type { Snippet } from 'svelte'
  import Icon from './Icon.svelte'
  let { severity = 'info', message, onclose = undefined, actions = undefined }:
    { severity?: 'info' | 'success' | 'caution' | 'critical'; message: string; onclose?: () => void; actions?: Snippet } = $props()
  const icon = $derived(severity === 'critical' ? 'error' : severity === 'caution' ? 'warning' : severity === 'success' ? 'check' : 'info')
</script>

<div class="infobar {severity}" role={severity === 'critical' ? 'alert' : 'status'}>
  <span class="sev"><Icon name={icon} size={16} /></span>
  <span class="msg">{message}</span>
  {#if actions}<span class="actions">{@render actions()}</span>{/if}
  {#if onclose}
    <button class="subtle square" aria-label="Close" onclick={onclose}><Icon name="dismiss" size={14} /></button>
  {/if}
</div>

<style>
  .infobar {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 48px;
    padding: 6px 6px 6px 16px;
    border: 1px solid var(--card-stroke);
    border-radius: var(--radius);
    background: var(--info-bg);
    backdrop-filter: blur(30px);
  }
  .info { background: color-mix(in srgb, var(--accent) 10%, var(--dialog)); }
  .success { background: var(--success-bg); }
  .caution { background: var(--caution-bg); }
  .critical { background: var(--critical-bg); }
  .sev { display: inline-flex; }
  .info .sev { color: var(--accent); }
  .success .sev { color: var(--success); }
  .caution .sev { color: var(--caution); }
  .critical .sev { color: var(--critical); }
  .msg { flex: 1; padding: 8px 0; }
  .actions { display: inline-flex; gap: 8px; }
</style>
