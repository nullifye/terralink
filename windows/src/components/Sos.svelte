<!-- Sends an SOS to everyone trusted, then shows how each of them stands until "I'm safe": the same
     steps and words as in the Mac and Android apps. -->
<script lang="ts">
  import { call } from '../lib/api'
  import { alerts } from '../lib/alerts.svelte'
  import { app } from '../lib/app.svelte'
  import { formatDateTime } from '../lib/format'
  import type { AlertState } from '../lib/types'
  import Icon from './Icon.svelte'

  const HOLD = 3000
  let problem = $state<string | null>(null)
  let pressed = $state(false)
  let timer: ReturnType<typeof setTimeout> | null = null

  const sos = $derived(alerts.sos)
  const trusted = $derived(app.trustedPeers)
  const ready = $derived(trusted.length > 0)

  // Back from Windows Settings, the answer may be another one.
  $effect(() => {
    const check = () => alerts.checkLocation()
    check()
    window.addEventListener('focus', check)
    return () => window.removeEventListener('focus', check)
  })

  function press() {
    if (!ready || pressed) return
    pressed = true
    problem = null
    timer = setTimeout(async () => {
      release()
      problem = await alerts.send()
    }, HOLD)
  }

  function release() {
    if (timer) clearTimeout(timer)
    timer = null
    pressed = false
  }
  $effect(() => release)

  /** Space or Enter can be held like the mouse. */
  function key(e: KeyboardEvent, down: boolean) {
    if (e.key !== ' ' && e.key !== 'Enter') return
    e.preventDefault()
    if (!down) release()
    else if (!e.repeat) press()
  }

  const color = (s: AlertState) =>
    s === 'OnMyWay' ? 'var(--success)'
      : s === 'Sounding' ? 'var(--accent-text)'
        : s === 'TotalSilence' || s === 'NoAnswer' ? 'var(--caution)' : 'var(--text-2)'

  const where = $derived.by(() => {
    if (sos?.location) return 'Sent to the people below'
    if (!alerts.locationAllowed) return 'Not allowed for TerraLink: the SOS goes out without it'
    if (alerts.locating === 'searching') return 'Getting your location… It follows by itself.'
    if (sos) return 'Not found. A PC usually needs Wi-Fi and the internet for this.'
    return 'Goes along with the SOS'
  })
</script>

<div class="page scroll">
  <div class="inner">
    <h1 class="title">SOS</h1>
    {#if sos}
      <div class="active">
        <div class="subtitle" style="color:var(--critical)">SOS is active</div>
        <div class="secondary">Since {formatDateTime(sos.startedEpoch)}. It ends when you click I'm safe, or after 2 hours.</div>
        <button class="safe" onclick={() => alerts.safe()}>I'm safe</button>
      </div>
    {:else}
      <p class="secondary">Makes the devices of everyone you trust sound a siren, even on silent, and sends them a message with your location.</p>
      <div class="hold">
        <button class="sos" class:pressed disabled={!ready} aria-label="Hold for 3 seconds to send an SOS"
          onpointerdown={press} onpointerup={release} onpointerleave={release} onpointercancel={release}
          onkeydown={(e) => key(e, true)} onkeyup={(e) => key(e, false)} onblur={release} oncontextmenu={(e) => e.preventDefault()}>
          <svg viewBox="0 0 160 160" aria-hidden="true">
            <circle class="track" cx="80" cy="80" r="75" />
            <circle class="part" cx="80" cy="80" r="75" pathLength="1" />
          </svg>
          <span>SOS</span>
        </button>
        <div class="secondary">{pressed ? 'Keep holding…' : 'Hold for 3 seconds to send'}</div>
      </div>
    {/if}
    {#if problem}<p class="problem" role="alert">{problem}</p>{/if}

    <h2 class="caption body-strong">Your location</h2>
    <div class="card">
      <div class="row">
        <span class="where">
          <span style="display:grid;color:{alerts.locationAllowed ? 'var(--critical)' : 'var(--text-3)'}"><Icon name="location" size={18} /></span>
          {where}
        </span>
        {#if !sos?.location}
          {#if !alerts.locationAllowed}
            <button class="btn" onclick={() => call('open_url', { url: 'ms-settings:privacy-location' })}>Allow</button>
          {:else if sos && alerts.locating !== 'searching'}
            <button class="btn" onclick={() => alerts.findLocation()}>Try again</button>
          {/if}
        {/if}
      </div>
    </div>

    <h2 class="caption body-strong">{sos ? 'Alerted' : `Who will be alerted (${trusted.length})`}</h2>
    <div class="card">
      {#if sos}
        {#each sos.people as p (p.peerId)}
          <div class="row"><span class="ellipsis">{p.name}</span><span class="v" style="color:{color(p.state)}">{p.label}</span></div>
        {:else}
          <div class="row">Nobody yet</div>
        {/each}
      {:else}
        {#each trusted as k (k.peerId)}
          {@const near = !!app.peers[k.peerId]}
          <div class="row">
            <span class="ellipsis">{app.peerName(k.peerId)}</span>
            <span class="v" style="color:{near ? 'var(--success)' : 'var(--text-2)'}">{near ? 'In range' : 'Out of range'}</span>
          </div>
        {:else}
          <div class="row secondary">You don't trust anyone yet. Open someone's info page and switch on Trusted peer.</div>
        {/each}
      {/if}
    </div>
    <p class="foot caption secondary">
      People out of range are alerted if they come into range while the SOS is active. A device sounds only if its owner
      trusts you too; everyone gets the message.
    </p>
    <p class="foot caption" style="color:var(--caution)">
      TerraLink reaches only TerraLink devices around you. It doesn't replace the emergency services.
    </p>
  </div>
</div>

<style>
  .page { padding: 24px; }
  .inner { max-width: 560px; margin: 0 auto; }
  h1 { margin: 0 0 8px; }
  h2 { margin: 22px 0 6px 2px; }
  p { margin: 0; }
  .card { overflow: hidden; }
  .row { display: flex; align-items: center; justify-content: space-between; gap: 16px; min-height: 44px; padding: 8px 16px; }
  .row + .row { border-top: 1px solid var(--divider); }
  .v { text-align: right; }
  .where { display: flex; align-items: center; gap: 10px; }
  .foot { margin: 8px 2px 0; }
  .problem { margin-top: 12px; color: var(--critical); text-align: center; }
  .active { display: flex; flex-direction: column; align-items: center; gap: 6px; margin-top: 14px; text-align: center; }
  .safe {
    width: 320px;
    max-width: 100%;
    margin-top: 12px;
    padding: 12px;
    border: none;
    border-radius: var(--radius-lg);
    background: #0f7b0f;
    color: #fff;
    font: 600 18px/24px var(--font-display);
  }
  .safe:hover { background: #0c690c; }
  .hold { display: flex; flex-direction: column; align-items: center; gap: 12px; margin-top: 24px; }
  .sos { position: relative; display: grid; place-items: center; width: 160px; height: 160px; padding: 0; border: none; border-radius: 80px; background: none; touch-action: none; }
  .sos span {
    display: grid;
    place-items: center;
    width: 128px;
    height: 128px;
    border-radius: 64px;
    background: #c42b1c;
    color: #fff;
    font: 700 38px/1 var(--font-display);
  }
  .sos:disabled span { background: var(--text-disabled); }
  .sos:focus-visible { outline: 2px solid var(--text); outline-offset: 3px; }
  svg { position: absolute; inset: 0; transform: rotate(-90deg); }
  circle { fill: none; stroke: #c42b1c; stroke-width: 9; }
  .sos:disabled circle { stroke: var(--text-disabled); }
  .track { opacity: 0.25; }
  .part { stroke-dasharray: 1; stroke-dashoffset: 1; transition: stroke-dashoffset 0.15s ease-out; }
  .pressed .part { stroke-dashoffset: 0; transition: stroke-dashoffset 3s linear; }
</style>
