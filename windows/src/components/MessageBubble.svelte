<!-- A message: who, when and its marks above; the text (links clickable) and any shared location
     inside. Right-click for Retry (a failed direct message), Copy and Copy link. -->
<script lang="ts">
  import { call } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { formatTime } from '../lib/format'
  import { linkify } from '../lib/links'
  import type { Message } from '../lib/types'
  import LocationCard from './LocationCard.svelte'
  import MenuFlyout, { type MenuItem } from './MenuFlyout.svelte'
  import StatusMark from './StatusMark.svelte'
  let { message: m, showSender, highlighted = false }: { message: Message; showSender: boolean; highlighted?: boolean } = $props()

  const parts = $derived(linkify(m.body))
  const links = $derived([...new Set(parts.filter((p) => p.url).map((p) => p.text))].slice(0, 3))
  let menu = $state<{ x: number; y: number; items: MenuItem[] } | null>(null)

  function open(url: string) {
    call('open_url', { url }).catch((e) => (app.lastError = String(e)))
  }

  function context(e: MouseEvent) {
    e.preventDefault()
    const items: MenuItem[] = []
    if (m.isOutgoing && m.status === 'failed' && m.recipientId) {
      items.push({ label: 'Retry', icon: 'retry', action: () => app.retry(m.messageId) })
    }
    items.push({ label: 'Copy', icon: 'copy', action: () => navigator.clipboard.writeText(m.text) })
    for (const l of links) items.push({ label: `Copy link (${l})`, icon: 'copy', action: () => navigator.clipboard.writeText(l) })
    menu = { x: e.clientX, y: e.clientY, items }
  }
</script>

<div class="msg" class:mine={m.isOutgoing}>
  <div class="meta caption">
    {#if showSender}<span class="body-strong">{m.isOutgoing ? 'You' : m.senderName}</span><span>·</span>{/if}
    <span>{formatTime(m.timestampEpoch)}</span>
    {#if !m.isOutgoing}<span>·</span><span>{m.hops <= 1 ? 'Direct' : `${m.hops} hops`}</span>{/if}
    <!-- Group messages are flooded and never confirmed: "sent" only means sent to the mesh. -->
    {#if m.isOutgoing && !m.groupId}<StatusMark status={m.status} />{/if}
  </div>
  <div class="bubble" class:lit={highlighted} role="article" oncontextmenu={context}>
    {#if m.body}
      <div class="text selectable">{#each parts as p}{#if p.url}<button class="link inline" onclick={() => open(p.url!)}>{p.text}</button>{:else}{p.text}{/if}{/each}</div>
    {/if}
    {#if m.location}
      <LocationCard location={m.location} label={m.isOutgoing ? 'My location' : m.senderName} />
    {/if}
  </div>
</div>
{#if menu}<MenuFlyout x={menu.x} y={menu.y} items={menu.items} onclose={() => (menu = null)} />{/if}

<style>
  .msg {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
  }
  .msg.mine { align-items: flex-end; }
  .meta {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 0 4px;
    color: var(--text-2);
    font-size: 11px;
  }
  .bubble {
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-width: min(560px, 75%);
    padding: 8px 12px;
    border-radius: var(--radius-lg);
    background: var(--card);
    border: 1px solid var(--card-stroke);
    transition: background 0.9s, box-shadow 0.9s;
  }
  .mine .bubble {
    background: color-mix(in srgb, var(--accent) 20%, var(--card));
    border-color: transparent;
  }
  /* A search result flashes, then fades back. */
  .bubble.lit {
    background: color-mix(in srgb, var(--caution) 40%, var(--card));
    box-shadow: 0 0 0 2px var(--caution);
    transition: background 0.2s, box-shadow 0.2s;
  }
  .text {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .inline {
    display: inline;
    text-decoration: underline;
  }
</style>
