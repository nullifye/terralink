<!-- Message info: when it was sent, received, delivered and read, how it travelled, and any
     mailbox that kept it. Only the rows the core has values for. -->
<script lang="ts">
  import { call } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { formatDateTimeSeconds } from '../lib/format'
  import type { MemberReceipt, MessageInfo } from '../lib/types'
  import Dialog from './Dialog.svelte'
  let { messageId }: { messageId: string } = $props()

  let info = $state<MessageInfo | null | undefined>(undefined)

  $effect(() => {
    const id = messageId
    // Delivery and read times can come in while the dialog is open.
    const m = Object.values(app.messages).flat().find((m) => m.messageId === id)
    void [m?.status, m?.receipts]
    call<MessageInfo | null>('message_info', { messageId: id }).then((i) => (info = i))
  })

  const rows = $derived.by((): [string, string][] => {
    const i = info
    if (!i) return []
    const out: [string, string][] = [['Sent', formatDateTimeSeconds(i.sentAt)]]
    if (i.receivedAt != null) out.push(['Received', formatDateTimeSeconds(i.receivedAt)])
    if (i.deliveredAt != null) out.push(['Delivered', formatDateTimeSeconds(i.deliveredAt)])
    if (i.readAt != null) out.push(['Read', formatDateTimeSeconds(i.readAt)])
    if (i.hops > 0) out.push(['Hops', i.hops === 1 && !i.isOutgoing ? 'Direct' : `${i.hops}`])
    if (i.arrival) out.push(['Arrived', i.arrival])
    if (i.signal) out.push(['Signal', i.signal])
    if (i.isOutgoing && i.attempts > 0) out.push(['Attempts', `${i.attempts}`])
    if (i.fromMailbox) out.push(['Delivery', 'Kept and handed over by another device'])
    if (i.mailboxHolders > 0) out.push(['Mailbox', `Kept in ${i.mailboxHolders} mailbox${i.mailboxHolders === 1 ? '' : 'es'}`])
    return out
  })

  /** What a member did with an own group message, and when. */
  function memberState(m: MemberReceipt): string {
    if (m.readAt != null) return `Read ${formatDateTimeSeconds(m.readAt)}`
    if (m.deliveredAt != null) return `Delivered ${formatDateTimeSeconds(m.deliveredAt)}`
    return m.needsUpdate ? 'Needs TerraLink 1.3.0' : 'Not confirmed yet'
  }

  const close = () => (app.infoMessage = null)
</script>

<Dialog title="Message info" onclose={close}>
  {#if info === null}
    <p class="secondary" style="margin:0">This message is no longer on this PC.</p>
  {:else if info}
    <div class="card group">
      {#each rows as [k, v]}
        <div class="row"><span>{k}</span><span class="v selectable">{v}</span></div>
      {/each}
    </div>
    {#if info.members.length}
      <h3 class="body-strong">Members</h3>
      <div class="card group">
        {#each info.members as m (m.peerId)}
          <div class="row"><span class="name">{m.displayName}</span><span class="v">{memberState(m)}</span></div>
        {/each}
      </div>
    {/if}
  {/if}
  {#snippet footer()}
    <button class="btn accent" onclick={close}>Done</button>
  {/snippet}
</Dialog>

<style>
  .group { overflow: hidden; }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    min-height: 40px;
    padding: 8px 16px;
  }
  .row + .row { border-top: 1px solid var(--divider); }
  h3 { margin: 16px 0 8px; }
  .name { overflow-wrap: anywhere; }
  .v { color: var(--text-2); text-align: right; }
</style>
