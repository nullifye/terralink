<!-- A Ring or an SOS from someone trusted, over everything else; during a call only a bar at the top. -->
<script lang="ts">
  import { call } from '../lib/api'
  import { alerts } from '../lib/alerts.svelte'
  import { app } from '../lib/app.svelte'
  import { formatDateTime } from '../lib/format'
  import Icon from './Icon.svelte'
  import LocationCard from './LocationCard.svelte'

  const a = $derived(alerts.list[0])
  const sos = $derived(a.kind === 'Sos')
  const sounds = $derived(alerts.sounding === a.id)
  const inCall = $derived(!!app.call)
  const more = $derived(alerts.list.length - 1)
  const title = $derived(sos ? `SOS from ${a.name}` : sounds || inCall ? `${a.name} is ringing this device` : `${a.name} rang this device`)

  let when = $state('')
  $effect(() => {
    const epoch = a.startedEpoch
    const update = async () => (when = (await call<string | null>('relative_time', { epoch })) ?? formatDateTime(epoch))
    update()
    const t = setInterval(update, 5000)
    return () => clearInterval(t)
  })
</script>

<div class="over" class:bar={inCall}>
  <div class="box" class:sos role="alertdialog" aria-modal={!inCall} aria-label={title}>
    <div class="head">
      <span class="mark" style="background:{sos ? '#c42b1c' : 'var(--accent-base)'}">
        {#if sos}SOS{:else}<Icon name="bell" size={24} />{/if}
      </span>
      <div>
        <div class="subtitle">{title}</div>
        <div class="secondary">{sos ? 'They need help' : 'So that you or this device can be found'} · {when}</div>
      </div>
    </div>
    {#if sos}
      {#if a.location}
        <LocationCard location={a.location} label={a.name} />
      {:else}
        <div class="secondary">No location yet. It shows here when it arrives.</div>
      {/if}
    {/if}
    {#if more > 0}<div class="caption secondary">{more} more alert{more === 1 ? '' : 's'} waiting</div>{/if}
    <div class="buttons">
      {#if sos}
        <button class="do" style="background:#0f7b0f" onclick={() => alerts.onMyWay(a)}>On my way</button>
        {#if !inCall}<button class="do" style="background:#005fb8" onclick={() => alerts.callThem(a)}>Call</button>{/if}
        <!-- Quiet first, with the alert still there to act on; then it goes away. -->
        {#if sounds}
          <button class="do" style="background:#c42b1c" onclick={() => alerts.answer(a, 'hush')}>Silence</button>
        {:else}
          <button class="do" style="background:#5d5d5d" onclick={() => alerts.answer(a, 'close')}>Close</button>
        {/if}
      {:else}
        <button class="do" style="background:{sounds ? '#c42b1c' : '#5d5d5d'}" onclick={() => alerts.answer(a, 'close')}>{sounds ? 'Stop' : 'Close'}</button>
      {/if}
    </div>
  </div>
</div>

<style>
  /* Over dialogs (50) and the call view (60). */
  .over { position: fixed; inset: 0; z-index: 70; display: grid; place-items: center; background: rgba(0, 0, 0, 0.5); }
  .over.bar { inset: 12px 0 auto; background: none; pointer-events: none; }
  .box {
    display: flex;
    flex-direction: column;
    gap: 16px;
    width: 460px;
    max-width: calc(100vw - 32px);
    padding: 24px;
    border: 1px solid var(--layer-stroke);
    border-radius: var(--radius-lg);
    background: var(--dialog);
    box-shadow: var(--shadow-dialog);
    pointer-events: auto;
  }
  .box.sos { border: 2px solid #c42b1c; }
  .bar .box { padding: 14px 16px; gap: 10px; }
  .head { display: flex; align-items: center; gap: 14px; }
  .mark { flex: none; display: grid; place-items: center; width: 52px; height: 52px; border-radius: 26px; color: #fff; font: 700 16px/1 var(--font-display); }
  .buttons { display: flex; gap: 8px; }
  .do { flex: 1; border: none; min-height: 40px; border-radius: var(--radius); color: #fff; font-weight: 600; }
  .do:hover { filter: brightness(1.1); }
  .do:focus-visible { outline: 2px solid var(--text); outline-offset: 2px; }
</style>
