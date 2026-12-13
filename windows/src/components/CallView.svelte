<!-- The call screen (as the Mac's CallView): who and the state, live stats, round controls, and the
     push-to-talk bar (hold it or the Space bar). A group call shows the group's name and who is in
     the call, with a talking indicator per person. -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import { pad2 } from '../lib/format'
  import type { ActiveCall } from '../lib/types'
  import Icon from './Icon.svelte'
  let { call: c }: { call: ActiveCall } = $props()

  const ptt = $derived(c.mode === 'pushToTalk')
  const group = $derived(c.groupId ? app.groups[c.groupId] : undefined)
  const groupName = $derived(c.groupId ? (group?.name ?? 'Group') : null)
  const kind = $derived(c.groupId ? (ptt ? 'Group walkie-talkie' : 'Group call') : ptt ? 'Walkie-talkie' : 'Voice call')
  /** The other device, or for a group call "group · host" while it rings here, then the group. */
  const title = $derived(
    groupName == null ? app.peerName(c.peerId)
      : c.state === 'ringingIncoming' ? `${groupName} · ${app.memberName(c.peerId, c.groupId)}`
      : groupName,
  )
  const participants = $derived(app.participants.length ? app.participants : (app.stats?.participants ?? []))
  const meId = $derived(app.identity?.peerId)
  const talkers = $derived(app.talking.map((id) => app.memberName(id, c.groupId)))
  const fmt = (s: number) => `${pad2(Math.floor(s / 60))}:${pad2(s % 60)}`
  const stateText = $derived.by(() => {
    switch (c.state) {
      case 'ringingIncoming': return `Incoming ${kind.toLowerCase()}…`
      case 'ringingOutgoing': return `Connecting… (${kind.toLowerCase()})`
      case 'ringingRemote': return `Ringing… (${kind.toLowerCase()})`
      case 'connected': return `${kind} · ${fmt(app.stats?.durationSecs ?? 0)}`
      default: return 'Call ended'
    }
  })
  const pttHint = $derived(
    talkers.length ? `${talkers.join(', ')} ${talkers.length === 1 ? 'is' : 'are'} talking…`
      : app.pttActive ? 'Transmitting…'
      : 'Hold the button below or the Space bar to talk',
  )

  function keydown(e: KeyboardEvent) {
    if (e.code === 'Space' && ptt && c.state === 'connected') {
      e.preventDefault()
      if (!e.repeat) app.setPtt(true)
    } else if (e.key === 'Escape') {
      c.state === 'ringingIncoming' ? app.declineIncoming() : app.hangUp()
    } else if (e.key === 'Enter' && c.state === 'ringingIncoming') {
      app.acceptIncoming()
    }
  }
  function keyup(e: KeyboardEvent) {
    if (e.code === 'Space') app.setPtt(false)
  }
</script>

<svelte:window onkeydown={keydown} onkeyup={keyup} onblur={() => app.setPtt(false)} />

<div class="smoke">
  <div class="callcard" role="dialog" aria-label="Call">
    <div class="avatar" class:talking={app.remoteTalking}>
      <Icon name={c.groupId ? 'people' : ptt ? 'walkie' : 'call'} size={36} />
    </div>
    <div class="name title">{title}</div>
    <div class="secondary">{stateText}</div>

    {#if c.groupId && participants.length}
      <ul class="people card" aria-label="In the call">
        {#each participants as id, i (id)}
          {@const talking = id === meId ? app.pttActive : app.talking.includes(id)}
          <li class:talking>
            <span class="who-icon"><Icon name={talking ? 'mic' : 'person'} size={14} /></span>
            <span class="ellipsis">{app.memberName(id, c.groupId)}</span>
            {#if i === 0}<span class="pill host">Host</span>{/if}
            <span class="spacer"></span>
            {#if talking}<span class="caption">Talking</span>{/if}
          </li>
        {/each}
      </ul>
    {/if}

    {#if c.state === 'connected'}
      {@const s = app.stats}
      <div class="stats">
        <div><b>{fmt(s?.durationSecs ?? 0)}</b><span class="caption secondary">Duration</span></div>
        <div><b>{(s?.packetLossPct ?? 0).toFixed(1)} %</b><span class="caption secondary">Packet loss</span></div>
        <div><b>{(s?.bitrateKbps ?? 0).toFixed(1)} kbps</b><span class="caption secondary">Bitrate</span></div>
        <div><b>{s?.bufferMs ?? 0} ms</b><span class="caption secondary">Buffer</span></div>
      </div>
      {#if s?.transport}
        <div class="caption secondary">{s.transport === 'Reconnecting' ? 'Reconnecting…' : `Via ${s.transport}`}</div>
      {/if}
      {#if ptt}
        <div class="caption" style="color:{app.remoteTalking ? 'var(--success)' : 'var(--text-2)'}">{pttHint}</div>
      {:else}
        <div class="caption tertiary">Use a headset for the clearest full-duplex calls.</div>
      {/if}
    {/if}

    <div class="controls">
      {#if c.state === 'ringingIncoming'}
        <button class="round" onclick={() => app.declineIncoming()}><span class="circle red"><Icon name="callEnd" size={24} /></span><span class="caption secondary">Decline</span></button>
        <button class="round" onclick={() => app.acceptIncoming()}><span class="circle green"><Icon name={ptt ? 'walkie' : 'call'} size={24} /></span><span class="caption secondary">Accept</span></button>
      {:else if c.state === 'connected'}
        <button class="round" onclick={() => app.setMuted(!app.muted)}>
          <span class="circle" class:muted={app.muted}><Icon name={app.muted ? 'micOff' : 'mic'} size={24} /></span>
          <span class="caption secondary">{app.muted ? 'Muted' : 'Mute'}</span>
        </button>
        <button class="round" onclick={() => app.hangUp()}><span class="circle red"><Icon name="callEnd" size={24} /></span><span class="caption secondary">End</span></button>
      {:else}
        <button class="round" onclick={() => app.hangUp()}><span class="circle red"><Icon name="callEnd" size={24} /></span><span class="caption secondary">Cancel</span></button>
      {/if}
    </div>

    {#if c.state === 'connected' && ptt}
      <button class="ptt" class:on={app.pttActive}
        onpointerdown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); app.setPtt(true) }}
        onpointerup={() => app.setPtt(false)} onpointercancel={() => app.setPtt(false)}>
        <Icon name="mic" size={20} /> {app.pttActive ? 'TRANSMITTING' : 'Hold to Talk'}
      </button>
    {/if}
  </div>
</div>

<style>
  .smoke {
    position: fixed;
    inset: 0;
    z-index: 60;
    display: grid;
    place-items: center;
    background: var(--smoke);
  }
  .callcard {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    width: 420px;
    padding: 32px 28px 28px;
    border: 1px solid var(--layer-stroke);
    border-radius: var(--radius-lg);
    background: var(--dialog);
    box-shadow: var(--shadow-dialog);
  }
  .avatar {
    display: grid;
    place-items: center;
    width: 88px;
    height: 88px;
    margin-bottom: 8px;
    border-radius: 44px;
    background: color-mix(in srgb, var(--accent) 16%, transparent);
    color: var(--accent);
  }
  .avatar.talking { background: color-mix(in srgb, var(--success) 18%, transparent); color: var(--success); }
  .name { font-size: 24px; line-height: 32px; max-width: 100%; text-align: center; overflow-wrap: anywhere; }
  .people {
    display: flex;
    flex-direction: column;
    width: 100%;
    max-height: 196px;
    margin: 10px 0 0;
    padding: 4px 0;
    list-style: none;
    overflow-y: auto;
  }
  .people li {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 32px;
    padding: 4px 14px;
  }
  .people li.talking { color: var(--success); }
  .who-icon { display: inline-flex; color: var(--text-2); }
  .talking .who-icon { color: var(--success); }
  .host { background: var(--subtle-hover); color: var(--text-2); }
  .spacer { flex: 1; }
  .stats {
    display: flex;
    gap: 18px;
    margin: 10px 0 4px;
    padding: 10px 14px;
    border-radius: var(--radius-lg);
    background: var(--card-secondary);
    border: 1px solid var(--card-stroke);
  }
  .stats div { display: flex; flex-direction: column; align-items: center; }
  .stats b { font-weight: 600; font-variant-numeric: tabular-nums; }
  .controls { display: flex; gap: 40px; margin-top: 16px; }
  .round {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    border: 0;
    background: none;
  }
  .circle {
    display: grid;
    place-items: center;
    width: 60px;
    height: 60px;
    border-radius: 30px;
    background: var(--control);
    border: 1px solid var(--control-stroke);
  }
  .round:hover .circle { filter: brightness(1.08); }
  .circle.red { background: #c42b1c; color: #fff; border: 0; }
  .circle.green { background: #0f7b0f; color: #fff; border: 0; }
  .circle.muted { background: var(--text); color: var(--solid-bg); }
  .ptt {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 10px;
    width: 100%;
    height: 56px;
    margin-top: 16px;
    border: 0;
    border-radius: var(--radius-lg);
    background: var(--accent);
    color: var(--on-accent);
    font-size: 16px;
    font-weight: 600;
    touch-action: none;
  }
  .ptt.on { background: var(--critical); color: #fff; }
</style>
