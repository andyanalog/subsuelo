<script>
  import { isMac } from './platform.js';
  // Output device and buffer size, switched while running.
  import { untrack } from 'svelte';
  import * as engine from './engine.js';

      let { audio = $bindable(null), latencyMs = 0, onchosen = () => {}, input = '', oninput = () => {}, stems = $bindable(null), onstems = () => {} } = $props();
  let inputs = $state([]);
  let inputInfo = $state(null);

  const SIZES = [32, 64, 128, 256, 512, 1024, 2048];
  let devices = $state([]);
  let busy = $state(false);
  let error = $state('');

    async function refresh() {
    devices = (await engine.audioDevices().catch(() => null)) ?? [];
    inputs = (await engine.inputDevices().catch(() => null)) ?? [];
  }
    async function toggleStems(on) {
    const r = await engine.setStems(on).catch((e) => ((error = String(e)), null));
    if (r) {
      stems = r;
      onstems(on);
    }
  }
  // A device switch changes how many outputs there are: refresh the routes.
    $effect(() => {
    const device = audio?.device; // only a device change should refresh
    if (device && untrack(() => stems?.on)) engine.setStems(true).then((r) => r && (stems = r));
  });
  async function chooseInput(name) {busy = true;
    error = '';
    try {
      inputInfo = await engine.setInput(name);
      oninput(name);
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }
  $effect(() => {
    refresh();
  });

  const current = $derived(devices.find((d) => d.name === audio?.device));
  const sizes = $derived(SIZES.filter((n) => !current || current.buffer_min == null || (n >= current.buffer_min && n <= current.buffer_max)));

  async function choose(device, buffer) {
    busy = true;
    error = '';
    try {
      const info = await engine.setAudio(device, buffer);
      if (info) {
        audio = info;
        onchosen({ device, buffer });
      }
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }
  const bufferValue = $derived(audio?.buffer && audio.buffer !== 'default' ? Number(audio.buffer) : null);
  const ms = (frames) => (audio?.sample_rate ? ((frames / audio.sample_rate) * 1000).toFixed(1) : '?');
</script>

<div class="audio">
  <div class="head">
    <b>Audio</b>
    {#if audio}<span class="note mono">{(audio.sample_rate / 1000).toFixed(1)} kHz · {audio.channels} outputs · {latencyMs > 0 ? `${latencyMs.toFixed(1)} ms to the speakers` : 'latency not reported'}</span>{/if}
    <button class="btn small" onclick={refresh} disabled={busy}>Rescan</button>
  </div>
    <div class="grid three">
    <label>Output
      <select disabled={busy} value={audio?.device ?? ''} onchange={(e) => choose(e.currentTarget.value || null, bufferValue)}>
        {#each devices as d}<option value={d.name} disabled={!d.usable}>{d.name}{d.is_default ? ' (system default)' : ''}{d.usable ? '' : ' (other sample rate)'}</option>{/each}
        {#if audio && !devices.some((d) => d.name === audio.device)}<option value={audio.device}>{audio.device}</option>{/if}
      </select>
    </label>
    <label>Buffer
      <select disabled={busy} value={bufferValue ?? ''} onchange={(e) => choose(audio?.device ?? null, e.currentTarget.value ? Number(e.currentTarget.value) : null)}>
        <option value="">Driver default</option>
                {#each sizes as n}<option value={n}>{n} frames · {ms(n)} ms</option>{/each}
      </select>
    </label>
    <label>Input (REC)
      <select disabled={busy} value={input} onchange={(e) => chooseInput(e.currentTarget.value)}>
        <option value="">System default</option>
        {#each inputs as n}<option value={n}>{n}</option>{/each}
        {#if input && !inputs.includes(input)}<option value={input}>{input} (not connected)</option>{/if}
      </select>
    </label>
  </div>
      <div class="stems">
    <div class="seg" role="group" aria-label="Output layout">
      <button class:on={!stems?.on} onclick={() => toggleStems(false)}>Stereo</button>
      <button class:on={!!stems?.on} onclick={() => toggleStems(true)}>Stems</button>
    </div>
    <span class="note">{stems?.on ? 'Each bank, the effect returns and the input on their own outputs.' : 'Everything on outputs 1–2.'}</span>
  </div>
  {#if stems?.on}
    <div class="routes mono">
      {#each stems.routes as r}<span><b>{r.channels}</b> {r.name}</span>{/each}
    </div>
    {#if stems.missing.length}
            {#if stems.missing.length === 1 && stems.missing[0] === 'Input'}
        <p class="note">This output has {audio?.channels ?? 2} channels: every stem fits except the input (17–18). Record the input straight from your interface in Ableton{isMac ? ', or use an 18-channel output such as BlackHole 64ch' : ', or use an output with 18 or more channels'}.</p>
      {:else}
        <p class="note">This output has {audio?.channels ?? 2} channels: {stems.missing.join(', ')} {stems.missing.length === 1 ? "doesn't" : "don't"} fit. {#if isMac}To record the stems in Ableton, choose BlackHole 16ch here and as Ableton's input (all but the input stem), or BlackHole 64ch for all of them.{:else}To record the stems in Ableton, choose an output with 16 or more channels here (an interface with loopback, or a virtual multichannel driver) and the same device as Ableton's input. Or use ☰ → Export, which writes every stem to WAV files.{/if}</p>
      {/if}
    {/if}
  {/if}
  {#if inputInfo}<p class="note mono">Recording from {inputInfo.device} · {inputInfo.channels} channel{inputInfo.channels === 1 ? '' : 's'} (the first two are used)</p>{/if}
  {#if busy}<p class="note">Switching…</p>{/if}
  {#if error}<p class="note err">{error}</p>{/if}
  <p class="note hint">Smaller buffers feel tighter but need more CPU; raise it if you hear dropouts. The input uses the same size. To see a live voice's whole delay, turn on Monitor in ☰ → Inputs. Switching keeps playing from where it was.</p>
</div>

<style>
  .audio { display: grid; gap: 12px; font-size: 13px; color: var(--mut); }
  .head { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
  .head > b { color: var(--ink); font-size: 15px; }
  .head .btn { margin-left: auto; }
    .grid { display: grid; grid-template-columns: 2fr 1fr; gap: 12px; }
  .grid.three { grid-template-columns: 2fr 1fr 2fr; }
  @media (max-width: 900px) { .grid { grid-template-columns: 1fr; } }
  label { display: grid; gap: 6px; }
  select { min-height: 40px; border: 0; border-radius: 10px; padding: 0 10px; background: var(--well); color: var(--ink); box-shadow: inset 0 1px 3px #0006; }
  .btn { min-height: 40px; padding: 0 14px; border: 0; border-radius: 10px; cursor: pointer; font-weight: 500; background: linear-gradient(var(--k1), var(--k2)); box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl); }
  .btn.small { min-height: 32px; padding: 0 10px; }
    .note { margin: 0; }
  .stems { display: flex; gap: 12px; align-items: center; flex-wrap: wrap; }
  .seg { display: inline-flex; background: var(--well); border-radius: 10px; padding: 3px; gap: 3px; }
  .seg button { min-height: 32px; padding: 0 12px; border: 0; border-radius: 8px; background: transparent; color: var(--mut); cursor: pointer; }
  .seg button.on { background: var(--k1); color: var(--ink); }
  .routes { display: flex; flex-wrap: wrap; gap: 6px 16px; color: var(--mut); }
  .routes b { color: var(--ink); }
  .err { color: var(--acc); }
</style>
