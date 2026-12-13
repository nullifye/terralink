<!-- A centred row for a call in the history: completed, declined, missed … -->
<script lang="ts">
  import { duration, formatTime } from '../lib/format'
  import type { CallRecord, Message } from '../lib/types'
  import Icon from './Icon.svelte'
  let { message, record, peerName, highlighted = false }: { message: Message; record: CallRecord; peerName: string; highlighted?: boolean } = $props()

  const ptt = $derived(record.mode === 'pushToTalk')
  const kind = $derived(ptt ? 'walkie-talkie call' : 'voice call')
  const out = $derived(message.isOutgoing)
  const content = $derived.by((): [string, boolean] => {
    switch (record.outcome) {
      case 'completed': return [`${ptt ? 'Walkie-talkie' : 'Voice call'} · ${duration(record.durationSecs)}`, false]
      case 'declined': return [out ? `${peerName} declined your ${kind}` : `You declined a ${kind}`, out]
      case 'missed': return [`Missed ${kind}`, true]
      case 'noAnswer': return [`${peerName} didn't answer`, true]
      case 'cancelled': return [`Cancelled ${kind}`, false]
      case 'failed': return [`${kind.charAt(0).toUpperCase()}${kind.slice(1)} failed`, true]
    }
  })
</script>

<div class="wrap">
  <div class="notice" class:alert={content[1]} class:lit={highlighted}>
    <Icon name={record.outcome === 'completed' ? (ptt ? 'walkie' : 'call') : 'callEnd'} size={14} />
    <span>{content[0]}</span>
    <span class="tertiary">{formatTime(message.timestampEpoch)}</span>
  </div>
</div>

<style>
  .wrap { display: flex; justify-content: center; }
  .notice {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 12px;
    border-radius: 12px;
    background: var(--card);
    border: 1px solid var(--card-stroke);
    font-size: 12px;
    color: var(--text-2);
    transition: background 0.9s;
  }
  .alert { color: var(--critical); }
  .lit { background: color-mix(in srgb, var(--caution) 35%, transparent); transition: background 0.2s; }
</style>
