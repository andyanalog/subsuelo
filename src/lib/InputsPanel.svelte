<script>
  import { micSettings } from './platform.js';
  // Live inputs: up to 4 strips from the audio interface, each a mono channel or a stereo pair,
  // with gain, monitoring through Subsuelo, drive and effect sends. REC records the chosen one.
  import Knob from './Knob.svelte';
  import { dbFmt, filterFmt } from './format.js';
  import * as engine from './engine.js';

    let { strips = $bindable(), recSource = $bindable(0), peaks = [0, 0, 0, 0], reduction = [0, 0, 0, 0], delay = null, channels = $bindable(2), onchange = () => {} } = $props();

  // Vocal chain per strip (gate → filter/EQ → compressor → de-esser), all off by default.
  const CHAIN_OFF = { gate: 0, filter: 0.5, low: 0, mid: 0, high: 0, comp: 0, deess: 0 };
  // A starting point for a voice: rumble out, a little air, gentle gate, compression and de-essing.
  const VOCAL = { gate: 0.3, filter: 0.68, low: -2, mid: 0, high: 3, comp: 0.5, deess: 0.4 };
  const chainOn = (s) => Object.keys(CHAIN_OFF).some((k) => (s[k] ?? CHAIN_OFF[k]) !== CHAIN_OFF[k]);
  let open = $state([false, false, false, false]);

  // Voice effects per strip (hard tune, harmonizer, vocoder), all off by default.
  const FX_OFF = { tune: 0, key: 0, scale: 0, harmony: 0, chord: 2, harmony_level: 0.7, vocoder: 0, carrier: 0, range: 0 };
  const FX_PRESETS = {
    'A Million Voices': { tune: 0.85, harmony: 1, harmony_level: 0.8, vocoder: 0 },
    'Hard tune': { tune: 1, harmony: 0, vocoder: 0 },
    Choir: { tune: 0.6, harmony: 2, chord: 4, harmony_level: 0.6, vocoder: 0 },
    Robot: { tune: 0, harmony: 0, vocoder: 1, carrier: 1 },
  };
  const KEYS = ['C', 'C♯', 'D', 'E♭', 'E', 'F', 'F♯', 'G', 'A♭', 'A', 'B♭', 'B'];
  const SCALES = ['Chromatic', 'Major', 'Minor', 'Major pentatonic', 'Minor pentatonic', 'Dorian'];
  const CHORDS = ['Octave down', 'Third up', 'Third + fifth', 'Fifth + octave', 'Choir (low octave, third, fifth)', 'Octaves'];
  // How low you sing: following lower notes takes longer to hear them (2.6 periods).
  const RANGES = [['Low (from 80 Hz)', 33], ['Medium (from 120 Hz)', 22], ['High (from 165 Hz)', 16]];
  const usesPitch = (s) => (s.tune ?? 0) > 0 || (s.harmony ?? 0) > 0 || ((s.vocoder ?? 0) > 0 && s.carrier === 1);
  // Microphone to ears, as the drivers report it. `delay`: { input, output, buffer, fx: [4], device } in ms.
  const total = (i) => delay.input + (delay.fx[i] ?? 0) + delay.output;
  const parts = (i) => `Input ${delay.input.toFixed(1)} ms + voice effects ${(delay.fx[i] ?? 0).toFixed(1)} ms + output ${delay.output.toFixed(1)} ms`;
  // What the output adds beyond its buffer: a few ms on wired outputs, 100 or more on Bluetooth.
  const slowOutput = $derived(!!delay && delay.output - delay.buffer > 40);
  const fxOn = (s) => (s.tune ?? 0) > 0 || (s.harmony ?? 0) > 0 || (s.vocoder ?? 0) > 0;
  let fxOpen = $state([false, false, false, false]);
  function setFx(i, values) {
    Object.assign(strips[i], values);
    push(i);
  }
  // Older saved strips: fill in the chain settings.
  $effect.pre(() => {
    for (let i = 0; i < strips.length; i++) {
      if (strips[i].comp === undefined) strips[i] = { ...CHAIN_OFF, ...strips[i] };
      if (strips[i].tune === undefined) strips[i] = { ...FX_OFF, ...strips[i] };
      if (strips[i].out === undefined) strips[i] = { ...strips[i], out: 1 };
    }
  });
  function setChain(i, values) {
    Object.assign(strips[i], values);
    push(i);
  }
  const offFmt = (v) => (v < 0.01 ? 'Off' : `${Math.round(v * 100)}%`);

  let error = $state('');
  // When each strip's input opened, and the last time it carried sound: a strip that hasn't
  // carried any sound since it opened is almost always macOS blocking the microphone.
  const since = [0, 0, 0, 0];
  const lastSound = [0, 0, 0, 0];
  let silent = $state(false);
  $effect(() => {
    const t = setInterval(() => {
      const now = Date.now();
      peaks.forEach((p, i) => { if (p > 0) lastSound[i] = now; });
      silent = strips.some((s, i) => s.on && since[i] && now - since[i] > 3000 && lastSound[i] < since[i]);
    }, 500);
    return () => clearInterval(t);
  });
  const db = (g) => (g <= 0.001 ? '−∞' : `${(20 * Math.log10(g)).toFixed(1)} dB`);

  // Choices: every single channel, then every pair.
  const routes = $derived([
    ...Array.from({ length: channels }, (_, c) => ({ key: `${c}-${c}`, label: `${c + 1}` })),
    ...Array.from({ length: Math.floor(channels / 2) }, (_, k) => ({ key: `${2 * k}-${2 * k + 1}`, label: `${2 * k + 1}–${2 * k + 2}` })),
  ]);

  const timers = {};
  function push(i, openNow = true) {
    clearTimeout(timers[i]);
    timers[i] = setTimeout(async () => {
      try {
        const info = await engine.setInputStrip(i, $state.snapshot(strips[i]), openNow);
        if (info?.channels) {
          channels = Math.min(8, info.channels);
          // A route the device doesn't have (a stereo pair saved with an interface, now a
          // mono built-in microphone): fall back to its first channel.
          for (const s of strips) {
            if (s.on && (s.left >= channels || s.right >= channels)) {
              s.left = 0;
              s.right = Math.min(1, channels - 1);
            }
          }
        }
        if (info) since[i] = Date.now();
        error = '';
      } catch (e) {
        error = String(e);
      }
      onchange();
    }, 40);
  }
  function setRoute(i, key) {
    const [l, r] = key.split('-').map(Number);
    strips[i].left = l;
    strips[i].right = r;
    push(i);
  }
  function add() {
    const i = strips.findIndex((s) => !s.on);
    if (i < 0) return;
    // Next free channel as a mono input.
    const used = new Set(strips.filter((s) => s.on).flatMap((s) => [s.left, s.right]));
    let c = 0;
    while (used.has(c) && c < channels - 1) c++;
        strips[i] = { on: true, left: c, right: c, gain: 1, monitor: false, drive: 0, delay: 0, reverb: 0, out: 1, ...CHAIN_OFF, ...FX_OFF };
    push(i);
  }
  function remove(i) {
    strips[i] = { ...strips[i], on: false, monitor: false };
    if (recSource === i) {
      recSource = strips.findIndex((s) => s.on);
      if (recSource < 0) recSource = 0;
      engine.setRecSource(recSource);
    }
    push(i, false);
  }
  function chooseRec(i) {
    recSource = i;
    engine.setRecSource(i);
    onchange();
  }
  const meter = (p) => Math.min(1, Math.sqrt(p));
</script>

<div class="inputs">
  <div class="head">
    <b>Inputs</b>
    <span class="note">From your audio interface (choose it in Settings). Monitor plays it through Subsuelo; use headphones with a mic to avoid feedback.</span>
    <button class="btn small" disabled={strips.every((s) => s.on)} onclick={add}>Add input</button>
  </div>
  {#if error}<p class="note err">{error}</p>{/if}
  {#if silent && !error}<p class="note err">No sound is coming in. If it's the computer's microphone, allow it in {micSettings}, then turn the input off and on.</p>{/if}
  {#if slowOutput && strips.some((s) => s.on && s.monitor)}<p class="note err">{delay.device || 'This output'} adds {Math.round(delay.output - delay.buffer)} ms by itself, whatever the buffer. Bluetooth does this: use wired headphones or an interface to sing live.</p>{/if}
  {#each strips as s, i}
    {#if s.on}
      <div class="strip">
        <div class="name">
          <b>In {i + 1}</b>
          <select aria-label="Interface channels for input {i + 1}" value={`${s.left}-${s.right}`} onchange={(e) => setRoute(i, e.currentTarget.value)}>
            {#each routes as r}<option value={r.key}>{r.label.includes('–') ? `Stereo ${r.label}` : `Mono ${r.label}`}</option>{/each}
          </select>
          <div class="meter" class:clip={peaks[i] >= 1} title="Level"><i style="transform: scaleX({meter(peaks[i] ?? 0)})"></i></div>
          {#if s.monitor && delay?.input > 0}<span class="mono ms" class:late={total(i) > 25} title={parts(i)}>{total(i).toFixed(0)} ms mic to ears</span>{/if}
        </div>
        <Knob label="Gain" min={0} max={4} def={1} bind:value={strips[i].gain} fmt={db} onchange={() => push(i)} />
        <button class="btn" class:on={s.monitor} onclick={() => { strips[i].monitor = !s.monitor; push(i); }}>Monitor</button>
        <Knob label="Drive" def={0} color="var(--c-kick)" bind:value={strips[i].drive} fmt={(v) => (v < 0.01 ? 'Off' : `${Math.round(v * 100)}%`)} onchange={() => push(i)} />
        <Knob label="Delay" def={0} color="var(--c-hat)" bind:value={strips[i].delay} onchange={() => push(i)} />
        <Knob label="Reverb" def={0} color="var(--c-mel)" bind:value={strips[i].reverb} onchange={() => push(i)} />
        <Knob label="Out" min={0} max={2} def={1} origin={1} bind:value={strips[i].out} fmt={db} onchange={() => push(i)} />
                <button class="btn" class:on={open[i]} class:lit={chainOn(s)} aria-expanded={open[i]} title="Gate, filter, EQ, compressor and de-esser" onclick={() => (open[i] = !open[i])}>Voice</button>
        <button class="btn" class:on={fxOpen[i]} class:lit={fxOn(s)} aria-expanded={fxOpen[i]} title="Hard tune, harmonizer and vocoder" onclick={() => (fxOpen[i] = !fxOpen[i])}>Effects</button>
        <label class="rec" title="REC records this input"><input type="radio" name="recsource" checked={recSource === i} onchange={() => chooseRec(i)} /> REC</label>
                <button class="x" aria-label="Remove input {i + 1}" onclick={() => remove(i)}>×</button>
      </div>
      {#if open[i]}
        <div class="chain" role="group" aria-label="Vocal chain for input {i + 1}">
          <Knob label="Gate" def={0} bind:value={strips[i].gate} fmt={(v) => (v < 0.01 ? 'Off' : `${Math.round(-70 + 50 * v)} dB`)} onchange={() => push(i)} />
          <Knob label="Filter" def={0.5} origin={0.5} bind:value={strips[i].filter} fmt={filterFmt} onchange={() => push(i)} />
          {#each [['low', 'Low'], ['mid', 'Mid'], ['high', 'High']] as [band, label]}
            <Knob {label} min={-24} max={12} step={0.5} def={0} origin={0} color="var(--c-hat)" bind:value={strips[i][band]} fmt={dbFmt} onchange={() => push(i)} />
          {/each}
          <Knob label="Comp" def={0} color="var(--c-kick)" bind:value={strips[i].comp} fmt={offFmt} onchange={() => push(i)} />
          <Knob label="De-ess" def={0} color="var(--c-mel)" bind:value={strips[i].deess} fmt={offFmt} onchange={() => push(i)} />
          <div class="gr" title="How much the gate, compressor and de-esser are turning it down">
            <span>Reduction</span>
            <div class="meter gr-m"><i style="transform: scaleX({Math.min(1, (reduction[i] ?? 0) / 24)})"></i></div>
            <em class="mono">{(reduction[i] ?? 0) < 0.5 ? '0' : `−${Math.round(reduction[i])}`} dB</em>
          </div>
          <div class="presets">
            <button class="btn small" onclick={() => setChain(i, VOCAL)}>Vocal preset</button>
            <button class="btn small" disabled={!chainOn(s)} onclick={() => setChain(i, CHAIN_OFF)}>All off</button>
          </div>
        </div>
      {/if}
      {#if fxOpen[i]}
        <div class="chain" role="group" aria-label="Voice effects for input {i + 1}">
          <Knob label="Tune" def={0} color="var(--c-mel)" bind:value={strips[i].tune} fmt={(v) => (v < 0.01 ? 'Off' : v > 0.99 ? 'Robot' : `${Math.round(v * 100)}%`)} onchange={() => push(i)} />
          <label class="pick">Key
            <span class="pair">
              <select aria-label="Key for input {i + 1}" value={s.key} onchange={(e) => setFx(i, { key: +e.currentTarget.value })}>
                {#each KEYS as k, n}<option value={n}>{k}</option>{/each}
              </select>
              <select aria-label="Scale for input {i + 1}" value={s.scale} onchange={(e) => setFx(i, { scale: +e.currentTarget.value })}>
                {#each SCALES as name, n}<option value={n}>{name}</option>{/each}
              </select>
            </span>
          </label>
          <label class="pick">Harmony
            <span class="pair">
              <select aria-label="Harmony for input {i + 1}" value={s.harmony} onchange={(e) => setFx(i, { harmony: +e.currentTarget.value })}>
                <option value={0}>Off</option>
                <option value={1}>Notes you play</option>
                <option value={2}>Intervals</option>
              </select>
              {#if s.harmony === 2}
                <select aria-label="Harmony intervals for input {i + 1}" value={s.chord} onchange={(e) => setFx(i, { chord: +e.currentTarget.value })}>
                  {#each CHORDS as name, n}<option value={n}>{name}</option>{/each}
                </select>
              {/if}
            </span>
          </label>
          {#if s.harmony > 0}
            <Knob label="Harmony" def={0.7} color="var(--c-hat)" bind:value={strips[i].harmony_level} fmt={offFmt} onchange={() => push(i)} />
          {/if}
          <Knob label="Vocoder" def={0} color="var(--c-kick)" bind:value={strips[i].vocoder} fmt={offFmt} onchange={() => push(i)} />
          {#if s.vocoder > 0}
            <label class="pick">Carrier
              <select aria-label="Vocoder carrier for input {i + 1}" value={s.carrier} onchange={(e) => setFx(i, { carrier: +e.currentTarget.value })}>
                <option value={0}>Synth</option>
                <option value={1}>Your pitch</option>
              </select>
            </label>
          {/if}
          {#if usesPitch(s)}
            <label class="pick">Voice range
              <select aria-label="Voice range for input {i + 1}" value={s.range ?? 0} onchange={(e) => setFx(i, { range: +e.currentTarget.value })}>
                {#each RANGES as [name, ms], n}<option value={n}>{name} · {ms} ms</option>{/each}
              </select>
            </label>
          {/if}
          <div class="presets">
            {#each Object.entries(FX_PRESETS) as [name, values]}<button class="btn small" onclick={() => setFx(i, values)}>{name}</button>{/each}
            <button class="btn small" disabled={!fxOn(s)} onclick={() => setFx(i, { tune: 0, harmony: 0, vocoder: 0 })}>All off</button>
          </div>
          <p class="note fxnote">
            {#if s.harmony === 1}Harmonies sing the synth notes being played: a MIDI keyboard, the keys in ☰ → Synth, or <code>synth</code> lines in your code. Turn the synth's Level down to hear only your voice.{:else if s.vocoder > 0 && s.carrier === 0}The vocoder makes the synth talk: play or code some synth notes. It works with the synth's Level down.{:else}Tune snaps your voice to the key's notes: low is a gentle glide, all the way up is the robotic sound.{/if}
            Tuned and harmony voices come out {RANGES[s.range ?? 0][1]} ms behind your voice (REC makes up for it on a tuned voice). A higher voice range is quicker; notes below it come out untuned.
          </p>
        </div>
      {/if}
    {/if}
  {/each}
  {#if strips.every((s) => !s.on)}<p class="note">No inputs yet. Add one to play a mic, guitar or synth through Subsuelo.</p>{/if}
</div>

<style>
  .inputs { display: grid; gap: 12px; font-size: 13px; color: var(--mut); }
  .head { display: flex; gap: 10px; align-items: baseline; flex-wrap: wrap; }
  .head b { color: var(--ink); font-size: 15px; }
  .head .btn { margin-left: auto; }
  .strip { display: flex; gap: 14px; align-items: center; flex-wrap: wrap; background: var(--well); border-radius: 14px; padding: 10px 14px; }
  .name { display: grid; gap: 6px; width: 150px; }
  .name b { color: var(--ink); }
  select { min-height: 34px; border: 0; border-radius: 8px; padding: 0 8px; background: var(--k2); color: var(--ink); }
  .meter { height: 6px; background: var(--trk); border-radius: 3px; overflow: hidden; }
  .meter i { display: block; height: 100%; width: 100%; background: var(--sink); transform-origin: left; }
  .meter.clip i { background: var(--acc); }
  .btn { min-height: 40px; padding: 0 14px; border: 0; border-radius: 10px; cursor: pointer; font-weight: 500; color: var(--ink); background: linear-gradient(var(--k1), var(--k2)); box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl); }
  .btn.on { background: var(--kon); color: var(--konk); }
  .btn.small { min-height: 30px; padding: 0 10px; }
  .btn:disabled { opacity: 0.5; }
  .rec { display: inline-flex; gap: 6px; align-items: center; color: var(--ink); font-weight: 600; cursor: pointer; }
  .rec input { accent-color: var(--acc); }
  .x { margin-left: auto; border: 0; background: none; color: var(--mut); font-size: 20px; cursor: pointer; width: 32px; height: 32px; }
    .note { margin: 0; }
  .btn.lit:not(.on) { box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl), inset 0 0 0 2px var(--acc); }
  .chain { display: flex; gap: 12px 14px; align-items: center; flex-wrap: wrap; margin: -6px 0 0 14px; padding: 10px 14px; border-left: 2px solid var(--trk); }
  .gr { display: grid; gap: 4px; width: 110px; }
  .gr em { font-style: normal; color: var(--ink); }
  .gr-m i { background: var(--acc); }
  .presets { display: grid; gap: 6px; }
  .err { color: var(--acc); }
  .ms { font-size: 11px; }
  .ms.late { color: var(--acc); }
  .pick { display: grid; gap: 4px; font-size: 12px; }
  .pair { display: flex; gap: 6px; }
  .presets { grid-auto-flow: column; grid-template-rows: repeat(3, auto); }
  .fxnote { flex-basis: 100%; font-size: 12px; }
  .fxnote code { color: var(--ink); }
</style>
