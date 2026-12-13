<!-- WinUI ToggleSwitch: 40×20 pill with a sliding knob; "On"/"Off" beside it. -->
<script lang="ts">
  let { checked, onchange, disabled = false, label = '', showState = true }:
    { checked: boolean; onchange: (v: boolean) => void; disabled?: boolean; label?: string; showState?: boolean } = $props()
</script>

<label class="toggle" class:on={checked} class:disabled>
  {#if showState}<span class="state">{checked ? 'On' : 'Off'}</span>{/if}
  <input type="checkbox" role="switch" aria-label={label} {checked} {disabled} onchange={(e) => onchange(e.currentTarget.checked)} />
  <span class="track"><span class="knob"></span></span>
</label>

<style>
  .toggle { position: relative; display: inline-flex; align-items: center; gap: 12px; }
  input { position: absolute; opacity: 0; pointer-events: none; }
  .track {
    position: relative;
    width: 40px;
    height: 20px;
    border: 1px solid var(--strong-fill);
    border-radius: 10px;
    background: var(--switch-off);
    transition: background 0.1s;
  }
  .knob {
    position: absolute;
    top: 50%;
    left: 4px;
    width: 12px;
    height: 12px;
    border-radius: 6px;
    background: var(--text-2);
    transform: translateY(-50%);
    transition: left 0.15s cubic-bezier(0.1, 0.9, 0.2, 1), width 0.1s;
  }
  .toggle:hover .knob { width: 14px; height: 14px; }
  .on .track { background: var(--accent); border-color: var(--accent); }
  .on .knob { left: 22px; background: var(--on-accent); }
  .on:hover .knob { left: 21px; }
  .disabled { opacity: 0.45; }
  input:focus-visible + .track { outline: 2px solid var(--text); outline-offset: 2px; }
</style>
