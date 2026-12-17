<!-- Quick Share: the same parts, in the same order and words, as in the Mac and Android apps. -->
<script lang="ts">
  import { bytes, fileNames, formatDateTime } from '../lib/format'
  import { fileCount, quickShare as share, type DeviceKind } from '../lib/quickshare.svelte'
  import Dialog from './Dialog.svelte'
  import Icon, { type IconName } from './Icon.svelte'
  import ToggleSwitch from './ToggleSwitch.svelte'

  let renaming = $state(false)
  let newName = $state('')

  const kindIcon: Record<DeviceKind, IconName> = { phone: 'phone', tablet: 'tablet', laptop: 'laptop', unknown: 'question' }
  const t = $derived(share.transfer)
  const title = $derived.by(() => {
    if (!t) return ''
    if (!t.sending && t.step === 'asking') return `${t.device} wants to send you ${fileCount(t.files.length)}`
    return `${t.sending ? 'To' : 'From'} ${t.device}`
  })

  // The code as one path, so no hairlines show between squares, with the empty border scanners need.
  const BORDER = 3
  const path = $derived(
    (share.code ?? []).flatMap((row, y) => row.map((on, x) => (on ? `M${x + BORDER} ${y + BORDER}h1v1h-1z` : ''))).join(''),
  )
  const side = $derived((share.code?.length ?? 0) + 2 * BORDER)

  function startRename() {
    newName = share.name
    renaming = true
  }

  function saveName() {
    share.rename(newName)
    renaming = false
  }
</script>

<div class="page scroll">
  <header>
    <h1 class="title">Quick Share</h1>
    <p class="secondary">Send files to nearby phones and computers, or get files from them. They don't need TerraLink, and the files don't go over the internet.</p>
  </header>

  {#if t}
    <section class="card" aria-label={title}>
      <div class="top">
        <Icon name={kindIcon[t.kind]} size={24} />
        <div class="grow">
          <div class="body-strong">{title}</div>
          <div class="secondary names">{fileNames(t.files.map((f) => f.name))} · {bytes(t.total)}</div>
        </div>
        {#if !share.busy}
          <button class="subtle square" title="Close" aria-label="Close" onclick={() => share.dismissTransfer()}><Icon name="dismiss" size={14} /></button>
        {/if}
      </div>
      {#if t.step === 'connecting'}
        <div class="row">
          <span class="spinner" aria-hidden="true"></span><span class="grow">Connecting…</span>
          <button class="btn" onclick={() => share.cancel()}>Cancel</button>
        </div>
      {:else if t.step === 'asking'}
        <div class="row">
          <div class="grow">
            {#if t.code}
              <div class="code mono selectable">{t.code}</div>
              <div class="secondary">Check that the other device shows the same code.</div>
            {/if}
          </div>
          {#if t.sending}
            <span class="secondary">Waiting for an answer…</span>
            <button class="btn" onclick={() => share.cancel()}>Cancel</button>
          {:else}
            <button class="btn accent" onclick={() => share.answer(true)}>Accept</button>
            <button class="btn" onclick={() => share.answer(false)}>Decline</button>
          {/if}
        </div>
      {:else if t.step === 'moving'}
        {@const percent = Math.min(100, (t.doneBytes / Math.max(t.total, 1)) * 100)}
        <div class="progress" role="progressbar" aria-label={title} aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(percent)}>
          <div class="bar" style="width:{percent}%"></div>
        </div>
        <div class="row">
          <span class="grow secondary digits">{bytes(t.doneBytes)} of {bytes(t.total)}{t.bytesPerSec > 0 ? ` · ${bytes(t.bytesPerSec)}/s` : ''}</span>
          <button class="btn" onclick={() => share.cancel()}>Cancel</button>
        </div>
      {:else if t.step === 'done'}
        <div class="row">
          <span class="good"><Icon name="check" size={16} /></span>
          <span class="grow good">{t.sending ? 'Sent' : 'Saved to Downloads'}</span>
          {#if t.saved.length === 1}<button class="btn" onclick={() => share.openFile(t.saved[0])}>Open</button>{/if}
          {#if t.saved.length}<button class="btn" onclick={() => share.showFiles(t.saved)}>Show in folder</button>{/if}
        </div>
      {:else}
        <div class="row bad" role="alert"><Icon name="warning" size={16} /><span class="grow">{t.why}</span></div>
      {/if}
    </section>
  {/if}

  <section class="card">
    <div class="row">
      <Icon name="receive" size={20} />
      <h2 class="body-strong grow">Receive</h2>
      <ToggleSwitch checked={share.receivingUntil !== null} label="Receive" onchange={(on) => share.setReceiving(on)} />
    </div>
    <div class="name">
      <span class="secondary">This device's name:</span>
      <button class="subtle" title="Change the name other devices see" disabled={share.busy} onclick={startRename}>
        <span class="body-strong ellipsis">{share.name}</span><Icon name="edit" size={14} />
      </button>
    </div>
    {#if share.receivingUntil !== null}
      <p class="secondary">Visible for {share.minutesLeft} more {share.minutesLeft === 1 ? 'minute' : 'minutes'}. Anyone on the same Wi-Fi can see this name.</p>
      <p class="secondary">On the other device, share a file, choose Quick Share and pick this name. You'll be asked before anything is saved to Downloads.</p>
    {:else}
      <p class="secondary">Turn on to let nearby devices find this one for 10 minutes.</p>
    {/if}
  </section>

  <section class="card">
    <div class="row">
      <Icon name="sendOutline" size={20} />
      <h2 class="body-strong grow">Send</h2>
      <button class="btn" disabled={share.busy || share.choosing} onclick={() => share.chooseFiles()}>{share.picked.length ? 'Add Files…' : 'Choose Files…'}</button>
    </div>
    {#if !share.picked.length}
      <p class="secondary">Choose files first, up to 4 GB each. Then pick a device, or scan a code with it.</p>
    {:else}
      <ul>
        {#each share.picked as f (f.path)}
          <li class="row file">
            <span class="secondary"><Icon name="document" size={16} /></span>
            <span class="grow ellipsis" title={f.path}>{f.name}</span>
            <span class="secondary digits">{bytes(f.size)}</span>
            <button class="subtle square" title="Remove" aria-label="Remove {f.name}" disabled={share.busy} onclick={() => share.unpick(f)}><Icon name="dismiss" size={12} /></button>
          </li>
        {/each}
      </ul>
      <div class="targets">
        <div class="grow near">
          <h3 class="body-strong">Nearby devices</h3>
          {#if !share.devices.length}
            <div class="row"><span class="spinner" aria-hidden="true"></span><span class="secondary">Looking…</span></div>
          {/if}
          {#each share.devices as d (d.id)}
            <button class="device" disabled={share.busy} onclick={() => share.send(d)}>
              <Icon name={kindIcon[d.kind]} size={20} />
              <span class="grow ellipsis">{d.name}</span>
              <span class="go">Send</span>
            </button>
          {/each}
          <p class="secondary">Put both devices on the same Wi-Fi. Phones usually appear only after they scan the code.</p>
        </div>
        {#if share.code}
          <div class="scan">
            <svg viewBox="0 0 {side} {side}" role="img" aria-label="Quick Share QR code" class:dim={share.busy} shape-rendering="crispEdges"><path d={path} /></svg>
            <div class="caption secondary">Scan with the phone's camera</div>
          </div>
        {/if}
      </div>
    {/if}
  </section>

  {#if share.history.length}
    <section class="card">
      <div class="row">
        <Icon name="clock" size={20} />
        <h2 class="body-strong grow">History</h2>
        <button class="btn" onclick={() => share.clearHistory()}>Clear</button>
      </div>
      <ul>
        {#each share.history as r (r.id)}
          <li class="row past">
            <span class="secondary"><Icon name={r.sent ? 'up' : 'down'} size={16} label={r.sent ? 'Sent' : 'Received'} /></span>
            <div class="grow">
              <div class="ellipsis">{fileNames(r.files)}</div>
              <div class="caption secondary">{r.sent ? 'To' : 'From'} {r.device} · {bytes(r.bytes)} · {formatDateTime(r.date / 1000)}</div>
              {#if r.problem}<div class="caption bad">{r.problem}</div>{/if}
            </div>
            {#if r.saved.length}
              <button class="subtle square" title="Show in folder" aria-label="Show in folder" onclick={() => share.showFiles(r.saved)}><Icon name="folder" size={16} /></button>
            {/if}
          </li>
        {/each}
      </ul>
    </section>
  {/if}
</div>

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
  .page { height: 100%; padding: 28px 40px 40px; }
  .page > * { max-width: 680px; margin-left: auto; margin-right: auto; }
  header { margin-bottom: 20px; }
  header p { margin-top: 4px; }
  h1, h2, h3, p, ul { margin: 0; }
  h2, h3 { font-size: 14px; line-height: 20px; }
  ul { padding: 0; list-style: none; }
  section { display: flex; flex-direction: column; gap: 10px; padding: 16px; margin-bottom: 12px; }
  .top { display: flex; align-items: flex-start; gap: 12px; }
  .row { display: flex; align-items: center; gap: 10px; }
  .grow { flex: 1; min-width: 0; }
  .names { overflow-wrap: anywhere; }
  .digits { font-variant-numeric: tabular-nums; }
  .name { display: flex; align-items: center; gap: 2px; }
  .name .subtle { min-width: 0; }
  .code { font-size: 26px; line-height: 34px; font-weight: 600; }
  .good { color: var(--success); display: inline-flex; }
  .bad { color: var(--caution); }
  .file { min-height: 32px; }
  /* The icon in line with the name. */
  .file > .secondary, .past > .secondary { display: inline-flex; }
  .past > .secondary { margin-top: 2px; }
  .past { align-items: flex-start; padding: 6px 0; }
  .progress { height: 4px; border-radius: 2px; background: var(--divider); overflow: hidden; }
  .bar { height: 100%; border-radius: 2px; background: var(--accent); transition: width 0.25s linear; }
  .targets { display: flex; align-items: flex-start; gap: 24px; padding-top: 12px; border-top: 1px solid var(--divider); }
  .near { display: flex; flex-direction: column; gap: 8px; }
  .device {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 40px;
    padding: 0 12px;
    border: 1px solid var(--card-stroke);
    border-radius: var(--radius);
    background: var(--control);
    text-align: left;
  }
  .device:hover:not(:disabled) { background: var(--control-hover); }
  .device:disabled { color: var(--text-disabled); }
  .device:focus-visible { outline: 2px solid var(--text); outline-offset: 1px; }
  .device:not(:disabled) .go { color: var(--accent-text); }
  .scan { display: flex; flex-direction: column; align-items: center; gap: 6px; }
  /* Dark on white in both themes, or scanners can't read it. */
  .scan svg { width: 172px; height: 172px; border-radius: var(--radius); background: #fff; fill: #000; }
  .scan .dim { opacity: 0.2; }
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
</style>
