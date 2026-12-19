<!-- The window: the devices pane on Mica, and a content layer for the open conversation or Settings
     (the Mac's NavigationSplitView), with dialogs and the call view above them. -->
<script lang="ts">
  import { onMount } from 'svelte'
  import { call, inTauri } from './lib/api'
  import { app } from './lib/app.svelte'
  import { alerts } from './lib/alerts.svelte'
  import AlertNotice from './components/AlertNotice.svelte'
  import AddPeer from './components/AddPeer.svelte'
  import BlockConfirm from './components/BlockConfirm.svelte'
  import Confirm from './components/Confirm.svelte'
  import CallView from './components/CallView.svelte'
  import Chat from './components/Chat.svelte'
  import Diagnostics from './components/Diagnostics.svelte'
  import Dialog from './components/Dialog.svelte'
  import GroupInfo from './components/GroupInfo.svelte'
  import InfoBar from './components/InfoBar.svelte'
  import LoraPin from './components/LoraPin.svelte'
  import MeshMap from './components/MeshMap.svelte'
  import MessageInfo from './components/MessageInfo.svelte'
  import NewGroup from './components/NewGroup.svelte'
  import Onboarding from './components/Onboarding.svelte'
  import PeerInfo from './components/PeerInfo.svelte'
  import PinSite from './components/PinSite.svelte'
  import QuickShare from './components/QuickShare.svelte'
  import SetupCheck from './components/SetupCheck.svelte'
  import UpdateDialog from './components/UpdateDialog.svelte'
  import { fileCount, quickShare } from './lib/quickshare.svelte'
  import { updater } from './lib/updater.svelte'
  import Settings from './components/Settings.svelte'
  import Sidebar from './components/Sidebar.svelte'
  import Sos from './components/Sos.svelte'

  const params = new URLSearchParams(location.search)

  function applyTheme(dark: boolean) {
    document.documentElement.dataset.theme = params.get('theme') ?? (dark ? 'dark' : 'light')
  }

  async function applyAccent() {
    try {
      const [base, dark1, light2] = (await call<string>('accent_color')).split(',')
      const root = document.documentElement.style
      if (base) root.setProperty('--accent-base', base)
      if (dark1) root.setProperty('--accent-dark1', dark1)
      if (light2) root.setProperty('--accent-light2', light2)
    } catch {
      // Keep the default Windows blue.
    }
  }

  onMount(() => {
    const media = matchMedia('(prefers-color-scheme: dark)')
    applyTheme(media.matches)
    const onTheme = (e: MediaQueryListEvent) => {
      applyTheme(e.matches)
      applyAccent()
    }
    media.addEventListener('change', onTheme)
    if (!inTauri) document.body.classList.add('no-mica')
    applyAccent()
    app.init()
    quickShare.init()
    return () => media.removeEventListener('change', onTheme)
  })
</script>

{#if !app.running}
  <Onboarding />
{:else}
  <div class="shell">
    <Sidebar />
    <main class="content">
      {#if app.lastError}
        <div class="error">
          <InfoBar severity="critical" message={app.lastError} onclose={() => (app.lastError = null)} />
        </div>
      {/if}
      {#if quickShare.request && !quickShare.open}
        <div class="error">
          <InfoBar message="{quickShare.request.device} wants to send you {fileCount(quickShare.request.files.length)}">
            {#snippet actions()}<button class="btn accent" onclick={() => quickShare.show()}>Show</button>{/snippet}
          </InfoBar>
        </div>
      {/if}
      {#if app.view.kind === 'settings'}
        <Settings />
      {:else if app.view.kind === 'map'}
        <MeshMap />
      {:else if app.view.kind === 'quickshare'}
        <QuickShare />
      {:else if app.view.kind === 'sos'}
        <Sos />
      {:else}
        {#key app.view.key}
          <Chat channelKey={app.view.key} />
        {/key}
      {/if}
    </main>
  </div>

  {#if app.showAddPeer}<AddPeer />{/if}
  {#if app.infoPeer}<PeerInfo peerId={app.infoPeer} />{/if}
  {#if app.showNewGroup}<NewGroup />{/if}
  {#if app.infoGroup}<GroupInfo groupId={app.infoGroup} />{/if}
  {#if app.blockCandidate}<BlockConfirm peerId={app.blockCandidate} />{/if}
  {#if app.infoMessage}<MessageInfo messageId={app.infoMessage} />{/if}
  {#if app.confirmation}<Confirm confirmation={app.confirmation} />{/if}
  {#if app.showPinSite}<PinSite />{/if}
  {#if app.showDiagnostics}<Diagnostics />{/if}
  {#if app.showSetupCheck}<SetupCheck />{/if}
  {#if updater.showDialog}<UpdateDialog />{/if}
  {#if quickShare.problem}
    <Dialog title="Quick Share" onclose={() => (quickShare.problem = null)}>
      <p style="margin:0">{quickShare.problem}</p>
      {#snippet footer()}<button class="btn accent" onclick={() => (quickShare.problem = null)}>OK</button>{/snippet}
    </Dialog>
  {/if}
  {#if app.lora.pinNeeded}<LoraPin />{/if}
  {#if app.call}<CallView call={app.call} />{/if}
  {#if alerts.list.length}<AlertNotice />{/if}
{/if}

<style>
  .shell {
    display: flex;
    height: 100%;
  }
  .content {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    background: var(--layer);
    border-top: 1px solid var(--layer-stroke);
    border-left: 1px solid var(--layer-stroke);
    border-top-left-radius: var(--radius-lg);
    overflow: hidden;
  }
  .content > :global(:last-child) {
    flex: 1;
    min-height: 0;
  }
  .error { padding: 12px 16px 0; }
</style>
