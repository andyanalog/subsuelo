<script>
  // Export N bars of the set: stems (WAV), a .mid of every hit, and the pad samples.
  import * as engine from './engine.js';
  import { pickFolder } from './files.js';

  let { code = '', projectName = 'Untitled', bpm = 120, onclose = () => {} } = $props();

  const BARS = [1, 2, 4, 8, 16, 32];
  let bars = $state(4);
  let stems = $state(true);
  let midi = $state(true);
  let samples = $state(true);
  let busy = $state(false);
  let result = $state(null);
  let error = $state('');
  const seconds = $derived((bars * 240) / bpm);

  async function go() {
    const base = await pickFolder('Export to which folder?');
    if (!base) return;
    busy = true;
    error = '';
    result = null;
    try {
      const folder = `${base.replace(/\/$/, '')}/${projectName} export`;
      result = await engine.exportSession(folder, bars, code, stems, midi, samples);
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }
</script>

<div class="export">
  <div class="head">
    <b>Export</b>
    <span class="note">Renders the steps and the code from the top of bar 1, faster than real time. Stems loop cleanly in Ableton (exact bar length).</span>
    <button class="btn small" onclick={onclose}>Close</button>
  </div>
  <div class="row">
    <div class="seg" role="group" aria-label="Length in bars">
      {#each BARS as n}<button class:on={bars === n} onclick={() => (bars = n)}>{n}</button>{/each}
    </div>
    <span class="note">bars · {seconds.toFixed(1)} s at {bpm} BPM</span>
  </div>
  <div class="row">
    <label><input type="checkbox" bind:checked={stems} /> Stems (master, banks, returns)</label>
    <label><input type="checkbox" bind:checked={midi} /> MIDI (a track per bank, Drum Rack notes)</label>
    <label><input type="checkbox" bind:checked={samples} /> Pad samples (trimmed)</label>
  </div>
  <div class="row">
    <button class="btn on" disabled={busy || !(stems || midi || samples)} onclick={go}>{busy ? 'Exporting…' : 'Choose folder and export'}</button>
  </div>
  {#if error}<p class="note err">{error}</p>{/if}
  {#if result}
    <p class="note">Wrote {result.files.length} file{result.files.length === 1 ? '' : 's'} ({result.seconds.toFixed(1)} s) to <span class="mono path">{result.folder}</span></p>
    <ul class="files mono">{#each result.files as f}<li>{f}</li>{/each}</ul>
  {/if}
</div>

<style>
  .export { display: grid; gap: 12px; font-size: 13px; color: var(--mut); }
  .head { display: flex; gap: 10px; align-items: baseline; flex-wrap: wrap; }
  .head b { color: var(--ink); font-size: 15px; }
  .head .btn { margin-left: auto; }
  .row { display: flex; gap: 10px 18px; align-items: center; flex-wrap: wrap; }
  label { display: inline-flex; gap: 6px; align-items: center; color: var(--ink); cursor: pointer; }
  input[type='checkbox'] { accent-color: var(--acc); width: 16px; height: 16px; }
  .seg { display: inline-flex; background: var(--well); border-radius: 10px; padding: 3px; gap: 3px; }
  .seg button { min-height: 32px; min-width: 36px; padding: 0 10px; border: 0; border-radius: 8px; background: transparent; color: var(--mut); cursor: pointer; }
  .seg button.on { background: var(--k1); color: var(--ink); }
  .btn { min-height: 40px; padding: 0 14px; border: 0; border-radius: 10px; cursor: pointer; font-weight: 500; color: var(--ink); background: linear-gradient(var(--k1), var(--k2)); box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl); }
  .btn.on { background: var(--kon); color: var(--konk); }
  .btn:disabled { opacity: 0.5; cursor: default; }
  .btn.small { min-height: 30px; padding: 0 10px; }
  .note { margin: 0; }
  .err { color: var(--acc); }
  .path { color: var(--ink); }
  .files { margin: 0; padding-left: 18px; max-height: 160px; overflow: auto; color: var(--ink); }
</style>
