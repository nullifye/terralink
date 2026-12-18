<!-- Quick Share, one step at a time: the same steps and words as in the Mac and Android apps. -->
<script lang="ts">
  import { bytes, fileNames, formatDateTime, minSec } from '../lib/format'
  import { app } from '../lib/app.svelte'
  import { call } from '../lib/api'
  import { WIFI_NOTICE, fileCount, filesDone, percent, quickShare as share, timeLeft, type DeviceKind, type ShareRecord } from '../lib/quickshare.svelte'
  import Dialog from './Dialog.svelte'
  import Icon, { type IconName } from './Icon.svelte'

  /** Hundreds of rows would only slow the page down. */
  const MAX_ROWS = 50
  const kindIcon: Record<DeviceKind, IconName> = { phone: 'phone', tablet: 'tablet', laptop: 'laptop', unknown: 'question' }

  let renaming = $state(false)
  let newName = $state('')

  const t = $derived(share.transfer)
  /** Then devices don't need the same Wi-Fi. */
  const bluetooth = $derived(!!app.bluetooth?.available && app.bluetooth.on)
  const title = $derived.by(() => {
    if (!t) return share.picked.length ? 'Send' : 'Quick Share'
    if (t.step === 'moving') return t.sending ? 'Sending' : 'Receiving'
    return t.sending ? 'Send' : 'Receive'
  })
  /** null where there is nothing to go back to: a running transfer goes on when another page is opened. */
  const back = $derived.by(() => {
    if (t) return share.busy ? null : () => share.dismissTransfer()
    return share.picked.length && !share.busy ? () => share.clearPicked() : null
  })

  // A failure: the first sentence says what happened, the rest what to do.
  const why = $derived.by(() => {
    const [first, ...rest] = (t?.why ?? '').split('. ')
    const p = t ? percent(t) : 0
    const more = p > 0 && p < 100 ? `It stopped at ${p}%, so the files have to be sent again from the beginning.` : rest.join('. ')
    return { first: first.replace(/\.$/, ''), more }
  })

  // The code as one path, so no hairlines show between squares, with the empty border scanners need.
  const BORDER = 3
  const path = $derived(
    (share.code ?? []).flatMap((row, y) => row.map((on, x) => (on ? `M${x + BORDER} ${y + BORDER}h1v1h-1z` : ''))).join(''),
  )
  const side = $derived((share.code?.length ?? 0) + 2 * BORDER)

  const count = (n: number) => (n === 1 ? '1 file' : `${n} files`)

  function startRename() {
    newName = share.name
    renaming = true
  }

  function saveName() {
    share.rename(newName)
    renaming = false
  }
</script>

{#snippet rowButton(r: ShareRecord)}
  {#if r.sent && r.sources?.length}
    <button class="btn" onclick={() => share.resend(r)}>{r.problem ? 'Retry' : 'Resend'}</button>
  {:else if r.saved.length === 1}
    <button class="btn" onclick={() => share.openFile(r.saved[0])}>Open</button>
  {:else if r.saved.length}
    <button class="btn" onclick={() => share.showFiles(r.saved)}>Show in folder</button>
  {/if}
{/snippet}

<div class="frame">
  <div class="page scroll">
    <header>
      {#if back}
        <button class="subtle square" title="Back" aria-label="Back" onclick={back}><Icon name="back" size={20} /></button>
      {/if}
      <div>
        <h1 class="title">{title}</h1>
        {#if !t && !share.picked.length}
          <p class="secondary">Works with any phone or computer that has Quick Share. Files never go over the internet.</p>
        {/if}
      </div>
    </header>

    {#if t}
      <div class="step">
        {#if t.step === 'connecting' || t.step === 'asking'}
          <span class="circle big-circle"><Icon name={kindIcon[t.kind]} size={38} /></span>
          <h2 class="subtitle">{t.sending ? `Sending to ${t.device}` : `${t.device} wants to send you ${fileCount(t.files.length)}`}</h2>
          <p class="secondary names">{fileNames(t.files.map((f) => f.name))} · {bytes(t.total)}</p>
          {#if t.code}
            <div class="digits-row" role="img" aria-label="Code {t.code}">
              {#each t.code as digit}<span class="card digit">{digit}</span>{/each}
            </div>
            <p>Continue only if the other device shows the same code.</p>
          {/if}
          {#if t.sending}
            <div class="wait secondary" role="status">
              <span class="spinner" aria-hidden="true"></span>{t.step === 'connecting' ? 'Connecting…' : 'Waiting for an answer…'}
            </div>
            <div class="buttons"><button class="btn" onclick={() => share.cancel()}>Cancel</button></div>
          {:else}
            {#if t.wifi !== 'nothing'}<p class={t.wifi === 'leave' ? 'secondary' : 'warning'}>{WIFI_NOTICE[t.wifi]}</p>{/if}
            <div class="buttons">
              <button class="btn accent" onclick={() => share.answer(true)}>Accept</button>
              <button class="btn" onclick={() => share.answer(false)}>Decline</button>
            </div>
          {/if}
        {:else if t.step === 'moving'}
          {@const p = percent(t)}
          {@const done = filesDone(t)}
          <div class="body-strong names">{t.sending ? 'To' : 'From'} {t.device}</div>
          <div class="ring" role="progressbar" aria-label={title} aria-valuemin="0" aria-valuemax="100" aria-valuenow={p}>
            <svg viewBox="0 0 100 100" aria-hidden="true">
              <circle class="track" cx="50" cy="50" r="46" />
              {#if p > 0}<circle class="part" cx="50" cy="50" r="46" pathLength="100" stroke-dasharray="{p} 100" />{/if}
            </svg>
            <div class="in-ring">
              <span class="percent">{p}%</span>
              <span class="secondary digits">{bytes(t.doneBytes)} of {bytes(t.total)}</span>
            </div>
          </div>
          <div class="left">{timeLeft(t) ?? 'Starting…'}</div>
          {#if t.bytesPerSec > 0}<div class="secondary digits">{bytes(t.bytesPerSec)}/s</div>{/if}
          <ul class="card">
            {#each t.files.slice(0, MAX_ROWS) as f, i}
              <li>
                <span class="grow ellipsis" title={f.name}>{f.name}</span>
                <span class={i < done ? 'good' : i === done ? 'now' : 'secondary'}>{i < done ? 'Done' : i === done ? 'Now' : 'Next'}</span>
              </li>
            {/each}
            {#if t.files.length > MAX_ROWS}<li class="secondary">and {t.files.length - MAX_ROWS} more</li>{/if}
          </ul>
          <p class="secondary">You can leave this page.</p>
          <div class="buttons"><button class="btn" onclick={() => share.cancel()}>Cancel</button></div>
        {:else if t.step === 'done'}
          <span class="circle mark ok"><Icon name="tick" size={48} /></span>
          <h2 class="subtitle">{t.sending ? 'Sent' : 'Saved to Downloads'}</h2>
          <p class="secondary names">{count(t.files.length)} · {bytes(t.total)} · {t.sending ? 'To' : 'From'} {t.device}</p>
          {@const rows = t.sending ? t.files.map((f) => ({ name: f.name, place: '' })) : t.saved}
          {#if rows.length}
            <ul class="card">
              {#each rows.slice(0, MAX_ROWS) as f}
                <li>
                  <span class="grow ellipsis" title={f.name}>{f.name}</span>
                  {#if f.place}<button class="subtle now" aria-label="Open {f.name}" onclick={() => share.openFile(f.place)}>Open</button>{/if}
                </li>
              {/each}
              {#if rows.length > MAX_ROWS}<li class="secondary">and {rows.length - MAX_ROWS} more</li>{/if}
            </ul>
          {/if}
          <div class="buttons">
            <button class="btn accent" onclick={() => share.dismissTransfer()}>Done</button>
            {#if t.sending}
              <button class="btn" onclick={() => share.sendToAnother()}>Send to another device</button>
            {:else}
              <button class="btn" onclick={() => share.showFiles(t.saved.map((f) => f.place))}>Show in folder</button>
            {/if}
          </div>
        {:else}
          <span class="circle mark no"><Icon name={t.network ? 'wifiOff' : 'important'} size={44} /></span>
          <div role="alert">
            <h2 class="subtitle">{why.first}</h2>
            {#if why.more}<p>{why.more}</p>{/if}
          </div>
          {#if t.network}
            <div class="card helps">
              <div class="body-strong">What helps</div>
              <div>Keep both devices on the same Wi-Fi, closer to the router.</div>
            </div>
          {/if}
          <div class="buttons">
            {#if t.sending}
              <button class="btn accent" onclick={() => share.retry()}>Try again</button>
            {:else}
              <button class="btn accent" onclick={() => share.dismissTransfer()}>Done</button>
            {/if}
          </div>
        {/if}
      </div>
    {:else if share.picked.length}
      <ul class="card">
        {#each share.picked as f (f.path)}
          <li>
            <span class="grow ellipsis" title={f.path}>{f.name}</span>
            <span class="secondary digits">{bytes(f.size)}</span>
            <button class="subtle square" title="Remove" aria-label="Remove {f.name}" disabled={share.busy} onclick={() => share.unpick(f)}><Icon name="dismiss" size={14} /></button>
          </li>
        {/each}
        <li>
          <span class="grow body-strong">{count(share.picked.length)} · {bytes(share.picked.reduce((n, f) => n + f.size, 0))}</span>
          <button class="subtle now" disabled={share.busy || share.choosing} onclick={() => share.chooseFiles()}>Add Files…</button>
        </li>
      </ul>
      <div class="targets">
        <section class="card near">
          <div class="head">
            <h2 class="body-strong grow">Click a device</h2>
            <span class="spinner" aria-hidden="true"></span><span class="secondary">{share.starting ? 'Connecting…' : 'Looking…'}</span>
          </div>
          {#if !share.devices.length}
            <p class="secondary">Nearby devices appear here. On a computer, turn on receiving first.</p>
          {/if}
          <div class="devices">
            {#each share.devices as d (d.id)}
              <button class="device" disabled={share.busy} aria-label="Send to {d.name}" onclick={() => share.send(d)}>
                <span class="circle"><Icon name={kindIcon[d.kind]} size={30} /></span>
                <span class="device-name">{d.name}</span>
                {#if d.bluetooth}<span class="caption secondary">Bluetooth</span>{/if}
              </button>
            {/each}
          </div>
          <p class="secondary last">
            {bluetooth
              ? "With Wi-Fi and Bluetooth switched on, a phone doesn't need the same Wi-Fi as another phone or a Windows PC. Other pairs, and any Mac, need the same Wi-Fi."
              : 'Both devices need the same Wi-Fi.'}
          </p>
        </section>
        {#if share.code}
          <section class="card scan">
            <svg viewBox="0 0 {side} {side}" role="img" aria-label="Quick Share QR code" class:dim={share.busy} shape-rendering="crispEdges"><path d={path} /></svg>
            <h2 class="body-strong">Sending to a phone?</h2>
            <p class="secondary">
              {bluetooth
                ? 'Open Quick Share on it to receive. On the same Wi-Fi, you can scan this with its camera instead.'
                : 'Scan this with its camera. Phones usually appear only after that.'}
            </p>
          </section>
        {/if}
      </div>
    {:else}
      <div class="tiles">
        <section class="tile send">
          <Icon name="bigUp" size={44} />
          <div class="space"></div>
          <h2 class="subtitle">Send</h2>
          <p>Drop files here</p>
          <div class="actions">
            <button class="btn choose" disabled={share.choosing} onclick={() => share.chooseFiles()}>Choose Files…</button>
          </div>
        </section>
        <section class="tile card">
          <div class="head">
            <span class="now"><Icon name="bigDown" size={44} /></span>
            <span class="grow"></span>
            {#if share.receivingUntil !== null}
              <div class="clock"><span>{minSec(share.secondsLeft)}</span><span class="secondary">minutes left</span></div>
            {/if}
          </div>
          <div class="space"></div>
          {#if share.receivingUntil === null}
            <h2 class="subtitle">Receive</h2>
            <p class="secondary">Be visible to nearby devices for 10 minutes</p>
            <div class="actions"><button class="btn" onclick={() => share.setReceiving(true)}>Turn On</button></div>
          {:else}
            <h2 class="subtitle">Receiving is on</h2>
            <p class="secondary">{bluetooth ? 'Others nearby' : 'Others on this Wi-Fi'} see this computer as</p>
            <button class="subtle name" title="Change the name other devices see" onclick={startRename}>
              <span class="body-strong ellipsis">{share.name}</span><span class="now"><Icon name="edit" size={16} /></span>
            </button>
            <div class="actions">
              <button class="btn" onclick={() => share.setReceiving(false)}>Stop</button>
              <button class="btn" onclick={() => share.addTime()}>Add 10 minutes</button>
            </div>
          {/if}
        </section>
      </div>

      {#if share.history.length}
        <div class="head recent">
          <h2 class="body-strong grow">Recent</h2>
          <button class="subtle now" onclick={() => share.clearHistory()}>Clear</button>
        </div>
        <ul class="card">
          {#each share.history as r (r.id)}
            <li class="past">
              <span class="badge" class:no={r.problem} class:ok={!r.problem && !r.sent}>
                <Icon name={r.problem ? 'warning' : r.sent ? 'up' : 'down'} size={18} label={r.sent ? 'Sent' : 'Received'} />
              </span>
              <div class="grow">
                <div class="ellipsis">{fileNames(r.files)}</div>
                <div class="caption secondary ellipsis">{r.sent ? 'To' : 'From'} {r.device} · {formatDateTime(r.date / 1000)}</div>
                {#if r.problem}<div class="caption bad">{r.problem}</div>{/if}
              </div>
              {@render rowButton(r)}
            </li>
          {/each}
        </ul>
      {/if}
    {/if}
  </div>
  {#if share.dropping}<div class="drop"><span class="subtitle">Drop to send</span></div>{/if}
</div>

{#if share.leaving && share.wifiNeed === 'leave'}
  <Dialog title="Leave your Wi-Fi for a moment?" onclose={() => share.leaveWifi(false)}>
    <p>
      To send to {share.leaving.name}, this PC leaves its Wi-Fi and joins a temporary network between the two devices. Its internet
      may stop until the files are sent. Then it goes back by itself.
    </p>
    {#snippet footer()}
      <button class="btn accent" onclick={() => share.leaveWifi(true)}>Send</button>
      <button class="btn" onclick={() => share.leaveWifi(false)}>Cancel</button>
    {/snippet}
  </Dialog>
{:else if share.leaving && share.wifiNeed === 'turnOn'}
  <Dialog title="Turn on Wi-Fi" onclose={() => share.leaveWifi(false)}>
    <p>
      To send this much to {share.leaving.name}, this PC joins a temporary network between the two devices. Turn on its Wi-Fi first. It
      doesn’t need to connect to a network.
    </p>
    {#snippet footer()}
      <button class="btn accent" onclick={() => { call('open_url', { url: 'ms-settings:network-wifi' }); share.leaveWifi(false) }}>Open Wi-Fi Settings</button>
      <button class="btn" onclick={() => share.leaveWifi(false)}>Cancel</button>
    {/snippet}
  </Dialog>
{:else if share.leaving && share.wifiNeed === 'missing'}
  <Dialog title="Wi-Fi needed" onclose={() => share.leaveWifi(false)}>
    <p>
      To send this much to {share.leaving.name}, this PC would join a temporary network between the two devices, but it has no Wi-Fi.
      Files up to 128 KB in all can still go over Bluetooth.
    </p>
    {#snippet footer()}
      <button class="btn accent" onclick={() => share.leaveWifi(false)}>OK</button>
    {/snippet}
  </Dialog>
{/if}

{#if renaming}
  <Dialog title="Name in Quick Share" onclose={() => (renaming = false)}>
    <p class="secondary" style="margin:0 0 12px">Separate from your TerraLink name.</p>
    <!-- svelte-ignore a11y_autofocus -->
    <input class="textbox" aria-label="Name" maxlength="60" bind:value={newName} autofocus onkeydown={(e) => e.key === 'Enter' && saveName()} />
    {#snippet footer()}
      <button class="btn accent" onclick={saveName}>Save</button>
      <button class="btn" onclick={() => (renaming = false)}>Cancel</button>
    {/snippet}
  </Dialog>
{/if}

<style>
  .frame { position: relative; height: 100%; }
  .page { height: 100%; padding: 28px 32px 40px; }
  .page > * { max-width: 780px; margin-left: auto; margin-right: auto; }
  h1, h2, p, ul { margin: 0; }
  h2.body-strong { font-size: 14px; line-height: 20px; }
  header { display: flex; align-items: center; gap: 10px; margin-bottom: 20px; }
  header p { margin-top: 4px; }
  .grow { flex: 1; min-width: 0; }
  .head { display: flex; align-items: flex-start; gap: 8px; }
  .digits { font-variant-numeric: tabular-nums; }
  .now { color: var(--accent-text); }
  .good { color: var(--success); }
  .bad { color: var(--caution); }
  .names { overflow-wrap: anywhere; }

  ul { padding: 0; list-style: none; }
  li { display: flex; align-items: center; gap: 10px; min-height: 44px; padding: 4px 8px 4px 16px; }
  li + li { border-top: 1px solid var(--divider); }
  li > :last-child:not(button) { margin-right: 8px; }

  /* Start */
  .tiles { display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 16px; }
  .tile { display: flex; flex-direction: column; align-items: flex-start; min-height: 220px; padding: 20px; border-radius: var(--radius-lg); }
  .tile > .head { align-self: stretch; }
  .tile.send { background: var(--accent); color: var(--on-accent); }
  .space { flex: 1; min-height: 12px; }
  .actions { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 12px; }
  /* The tile's colours the other way round. */
  .btn.choose, .btn.choose:hover:not(:disabled), .btn.choose:active:not(:disabled) {
    border-color: transparent;
    background: var(--on-accent);
    color: var(--accent);
  }
  .btn.choose:hover:not(:disabled) { opacity: 0.9; }
  .btn.choose:focus-visible { outline-color: var(--on-accent); outline-offset: 2px; }
  .clock { display: flex; flex-direction: column; align-items: flex-end; }
  .clock > :first-child { font: 600 28px/34px var(--font-display); font-variant-numeric: tabular-nums; }
  .name { display: flex; align-items: center; gap: 6px; max-width: 100%; margin-left: -8px; }
  .recent { align-items: center; margin-top: 24px; margin-bottom: 6px; }
  .past { min-height: 60px; padding: 8px 16px; }
  .past > .btn { margin-right: 0; }
  .badge { display: inline-flex; padding: 9px; border-radius: 8px; background: #0062cc; color: #fff; }

  /* White on these reads well in both themes. */
  .ok { background: #1f7a38; color: #fff; }
  .no { background: #b34700; color: #fff; }

  /* Send */
  .targets { display: flex; align-items: stretch; gap: 16px; margin-top: 16px; }
  .near { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 16px; padding: 18px; }
  .near .head { align-items: center; }
  .last { margin-top: auto; }
  .devices { display: grid; grid-template-columns: repeat(auto-fill, minmax(104px, 1fr)); gap: 12px; }
  .device {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 8px 4px;
    border: 0;
    border-radius: var(--radius-lg);
    background: transparent;
  }
  .device:hover:not(:disabled) { background: var(--subtle-hover); }
  .device:active:not(:disabled) { background: var(--subtle-pressed); }
  .device:disabled { color: var(--text-disabled); }
  .device:focus-visible { outline: 2px solid var(--text); outline-offset: 1px; }
  .device-name {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
    overflow-wrap: anywhere;
    font-weight: 600;
  }
  .circle {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 72px;
    height: 72px;
    flex: none;
    border-radius: 50%;
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent-text);
  }
  .scan { display: flex; flex-direction: column; align-items: center; width: 236px; flex: none; padding: 18px; text-align: center; }
  /* Dark on white in both themes, or scanners can't read it. */
  .scan svg { width: 184px; height: 184px; margin-bottom: 10px; border-radius: var(--radius); background: #fff; fill: #000; }
  .scan .dim { opacity: 0.2; }

  /* A transfer */
  .step { display: flex; flex-direction: column; align-items: center; max-width: 440px; text-align: center; }
  .step > .card { align-self: stretch; margin-top: 20px; text-align: left; }
  .step h2 { margin-top: 16px; overflow-wrap: anywhere; }
  .step p { margin-top: 6px; }
  .step .digits-row + p { margin-top: 14px; }
  .step > .card + p { margin-top: 18px; }
  .big-circle { width: 88px; height: 88px; }
  .circle.mark { width: 100px; height: 100px; color: #fff; }
  .circle.ok { background: #1f7a38; }
  .circle.no { background: #b34700; }
  .digits-row { display: flex; gap: 10px; margin-top: 24px; }
  .digit { display: flex; align-items: center; justify-content: center; width: 56px; height: 70px; font: 600 38px/1 var(--font-display); }
  .wait { display: flex; align-items: center; gap: 8px; margin-top: 24px; }
  .buttons { display: flex; align-self: stretch; gap: 10px; margin-top: 20px; }
  .buttons .btn { flex: 1; min-height: 40px; }
  .ring { position: relative; width: 200px; height: 200px; margin: 16px 0; }
  .ring svg { width: 100%; height: 100%; transform: rotate(-90deg); fill: none; stroke: var(--accent); stroke-width: 7; }
  .track { opacity: 0.18; }
  .part { stroke-linecap: round; transition: stroke-dasharray 0.25s linear; }
  .in-ring { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; }
  .percent { font: 600 44px/52px var(--font-display); font-variant-numeric: tabular-nums; }
  .left { font: 600 18px/26px var(--font-display); }
  .helps { display: flex; flex-direction: column; gap: 6px; padding: 16px; }

  .drop {
    position: absolute;
    inset: 12px;
    display: flex;
    align-items: center;
    justify-content: center;
    border: 3px dashed var(--accent);
    border-radius: var(--radius-lg);
    background: color-mix(in srgb, var(--accent) 12%, transparent);
    pointer-events: none;
  }
  .drop span { padding: 12px 24px; border-radius: 999px; background: var(--flyout); box-shadow: var(--shadow-flyout); }
  .spinner {
    width: 16px;
    height: 16px;
    flex: none;
    border: 2px solid var(--divider);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.9s linear infinite;
  }
  @keyframes spin { to { transform: rotate(360deg); } }
  .warning { color: var(--caution); }
</style>
