<!-- Group info: members with Admin and You badges and a reachable dot. The admin adds, removes and
     renames; anyone can leave (the admin leaving ends the group for everyone). -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import { groupKey, type GroupMember } from '../lib/types'
  import { player } from '../lib/voice.svelte'
  import Dialog from './Dialog.svelte'
  import Icon from './Icon.svelte'
  import PeerPicker from './PeerPicker.svelte'
  let { groupId }: { groupId: string } = $props()

  const group = $derived(app.groups[groupId])
  const admin = $derived(!!group?.isAdmin && !group.left)
  /** Trusted peers not in the group yet. */
  const candidates = $derived(app.trustedPeers.filter((k) => !group?.members.some((m) => m.peerId === k.peerId)))

  type Mode = { kind: 'info' } | { kind: 'rename' } | { kind: 'add' } | { kind: 'remove'; member: GroupMember } | { kind: 'leave' } | { kind: 'delete' }
  let mode = $state<Mode>({ kind: 'info' })
  let busy = $state(false)
  let newName = $state('')
  let picked = $state<string[]>([])

  function startRename() {
    newName = group?.name ?? ''
    mode = { kind: 'rename' }
  }

  function startAdd() {
    picked = []
    mode = { kind: 'add' }
  }

  const close = () => (app.infoGroup = null)
  const back = () => (mode = { kind: 'info' })

  async function run(action: () => Promise<boolean | void>) {
    busy = true
    const ok = await action()
    busy = false
    if (ok !== false) back()
  }

  async function leave() {
    busy = true
    const ok = await app.leaveGroup(groupId)
    busy = false
    if (ok) close()
  }

  const key = $derived(groupKey(groupId))
  const anyMessages = $derived(!!app.messages[key]?.length || !!app.hasEarlier[key])

  function deleteChat() {
    app.confirmation = {
      message: `Delete the messages in ${group?.name}? They're removed from this device only; you stay in the group.`,
      confirm: 'Delete',
      run: () => app.deleteChat(key),
    }
  }

  async function remove() {
    busy = true
    player.stop()
    const ok = await app.deleteGroup(groupId)
    busy = false
    if (ok) close()
  }
</script>

{#if !group}
  <Dialog title="Group" onclose={close}>
    <p class="secondary" style="margin:0">This group no longer exists here.</p>
    {#snippet footer()}<button class="btn accent" onclick={close}>Done</button>{/snippet}
  </Dialog>
{:else if mode.kind === 'rename'}
  <Dialog title="Rename group" onclose={back}>
    <!-- svelte-ignore a11y_autofocus -->
    <input class="textbox" maxlength="48" bind:value={newName} autofocus
      onkeydown={(e) => e.key === 'Enter' && newName.trim() && run(() => app.renameGroup(groupId, newName.trim()))} />
    {#snippet footer()}
      <button class="btn accent" disabled={!newName.trim() || busy} onclick={() => run(() => app.renameGroup(groupId, newName.trim()))}>Save</button>
      <button class="btn" onclick={back}>Cancel</button>
    {/snippet}
  </Dialog>
{:else if mode.kind === 'add'}
  <Dialog title="Add members" width={480} onclose={back}>
    {#if candidates.length === 0 && app.trustedPeers.length > 0}
      <p class="secondary" style="margin:0">Every trusted peer is already in {group.name}. Mark more peers as trusted to add them.</p>
    {:else}
      <PeerPicker candidates={candidates} bind:selected={picked} max={Math.max(0, 32 - group.members.length)} />
    {/if}
    {#snippet footer()}
      <button class="btn accent" disabled={!picked.length || busy} onclick={() => run(() => app.addGroupMembers(groupId, picked))}>Add</button>
      <button class="btn" onclick={back}>Cancel</button>
    {/snippet}
  </Dialog>
{:else if mode.kind === 'remove'}
  {@const member = mode.member}
  <Dialog title="Remove {member.displayName}?" onclose={back}>
    <p style="margin:0">{member.displayName} stops getting {group.name}'s messages and calls. Messages already sent stay on their device.</p>
    {#snippet footer()}
      <button class="btn danger" disabled={busy} onclick={() => run(() => app.removeGroupMember(groupId, member.peerId))}>Remove</button>
      <button class="btn" onclick={back}>Cancel</button>
    {/snippet}
  </Dialog>
{:else if mode.kind === 'leave'}
  <Dialog title="Leave {group.name}?" onclose={back}>
    <p style="margin:0">
      {group.isAdmin
        ? "You created this group, so leaving ends it for everyone. Everyone keeps the history, but nobody can send to it any more."
        : "You'll stop getting this group's messages and calls. The history stays here, read-only."}
    </p>
    {#snippet footer()}
      <button class="btn danger" disabled={busy} onclick={leave}>{group.isAdmin ? 'End group' : 'Leave'}</button>
      <button class="btn" onclick={back}>Cancel</button>
    {/snippet}
  </Dialog>
{:else if mode.kind === 'delete'}
  <Dialog title="Delete {group.name}?" onclose={back}>
    <p style="margin:0">{app.deleteGroupWarning(group)}</p>
    {#snippet footer()}
      <button class="btn danger" disabled={busy} onclick={remove}>Delete</button>
      <button class="btn" onclick={back}>Cancel</button>
    {/snippet}
  </Dialog>
{:else}
  <Dialog width={480} onclose={close}>
    <div class="header">
      <span class="avatar"><Icon name="people" size={40} /></span>
      <div class="subtitle name">
        <span class="ellipsis">{group.name}</span>
        {#if admin}
          <button class="subtle square" title="Rename" aria-label="Rename group" onclick={startRename}>
            <Icon name="edit" size={16} />
          </button>
        {/if}
      </div>
      <div class="caption secondary">
        {group.left ? "You're no longer in this group" : `${group.members.length} member${group.members.length === 1 ? '' : 's'} · end-to-end encrypted`}
      </div>
    </div>

    <div class="section">
      <h3 class="caption body-strong">Members</h3>
      {#if admin && group.members.length < 32}
        <button class="btn small" onclick={startAdd}>
          <Icon name="personAdd" size={16} /> Add members
        </button>
      {/if}
    </div>
    <div class="card group">
      {#each group.members as m (m.peerId)}
        <div class="row">
          <span class="dot" class:on={m.isMe || m.isReachable} title={m.isMe ? 'This PC' : m.isReachable ? 'Reachable now' : 'Out of range'}></span>
          <span class="who ellipsis">{m.isMe ? (app.identity?.displayName ?? m.displayName) : m.displayName}</span>
          {#if m.peerId === group.adminId}<span class="pill admin">Admin</span>{/if}
          {#if m.isMe}<span class="pill you">You</span>{/if}
          <span class="spacer"></span>
          {#if !m.isMe && m.isReachable}<span class="caption secondary">{m.canCall ? 'Reachable' : 'Messages only'}</span>{/if}
          {#if admin && !m.isMe}
            <button class="subtle square" title="Remove {m.displayName}" aria-label="Remove {m.displayName}" onclick={() => (mode = { kind: 'remove', member: m })}>
              <Icon name="personDelete" size={16} />
            </button>
          {/if}
        </div>
      {/each}
    </div>
    <p class="foot caption secondary">
      {group.left
        ? 'The history stays here, read-only.'
        : 'Only the creator adds, removes or renames. Group messages aren’t confirmed; members who are away may get them up to a day later.'}
    </p>

    <div class="card group">
      {#if !group.left}
        <div class="row">
          <button class="link leave" onclick={() => (mode = { kind: 'leave' })}>
            <Icon name="leave" size={16} /> {group.isAdmin ? 'Leave and end the group' : 'Leave group'}
          </button>
        </div>
        <div class="row">
          <button class="link leave" disabled={!anyMessages} onclick={deleteChat}><Icon name="trash" size={16} /> Delete chat</button>
        </div>
      {/if}
      <div class="row">
        <button class="link leave" onclick={() => (mode = { kind: 'delete' })}><Icon name="trash" size={16} /> Delete group</button>
      </div>
    </div>
    <p class="foot caption secondary">
      {group.left
        ? 'Deleting removes the group and its messages from this PC.'
        : group.isAdmin
          ? 'You created this group: leaving or deleting it ends it for everyone. Deleting the chat removes only its messages from this PC.'
          : 'Leaving keeps the messages on this PC; deleting the group removes them too. Deleting the chat removes only the messages: you stay in the group.'}
    </p>

    {#snippet footer()}
      <button class="btn accent" onclick={close}>Done</button>
    {/snippet}
  </Dialog>
{/if}

<style>
  .header {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    margin-bottom: 8px;
  }
  .avatar {
    display: grid;
    place-items: center;
    width: 72px;
    height: 72px;
    border-radius: 36px;
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    color: var(--accent-text);
  }
  .name { display: flex; align-items: center; gap: 4px; max-width: 100%; }
  .section {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin: 18px 0 6px 2px;
  }
  h3 { margin: 0; color: var(--text); }
  .small { min-height: 28px; padding: 2px 10px; font-size: 13px; gap: 6px; }
  .group { overflow: hidden; margin-bottom: 0; }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 44px;
    padding: 6px 8px 6px 16px;
  }
  .row + .row { border-top: 1px solid var(--divider); }
  .who { min-width: 0; }
  .spacer { flex: 1; }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 4px;
    flex: none;
    background: var(--text-3);
  }
  .dot.on { background: var(--success); }
  .admin { background: color-mix(in srgb, var(--accent) 18%, transparent); color: var(--accent-text); }
  .you { background: var(--subtle-hover); color: var(--text-2); }
  .leave { display: inline-flex; align-items: center; gap: 6px; color: var(--critical); }
  .leave:disabled { color: var(--text-3); cursor: default; }
  .foot { margin: 6px 2px 14px; }
</style>
