<script>
  // The built-in synth: presets, every setting, and a keyboard to play it: on screen, with the
  // laptop's keys (while the Synth view or window is the one in front) or a MIDI keyboard on channel 5.
  import { onDestroy } from 'svelte';
  import Knob from './Knob.svelte';
  import * as engine from './engine.js';

  let { synth = $bindable(), lk = () => ({}), onedit = () => {} } = $props();

  const WAVES = [['saw', 'Saw'], ['square', 'Square'], ['triangle', 'Tri'], ['sine', 'Sine']];
  const BASE = { wave1: 'saw', wave2: 'saw', osc2: 0.5, detune: 8, osc2_octave: 0, sub: 0.2, noise: 0, cutoff: 0.55, resonance: 0.25, env_amount: 0.3, key_track: 0.5, velocity: 0.3, attack: 0.005, decay: 0.3, sustain: 0.7, release: 0.25, f_attack: 0.005, f_decay: 0.35, f_sustain: 0.2, f_release: 0.3, glide: 0, drive: 0, level: 0.7, delay: 0, reverb: 0.15, octave: 0 };
  const PRESETS = {
    Init: BASE,
    Bass: { ...BASE, wave2: 'square', osc2: 0.4, detune: 4, sub: 0.6, cutoff: 0.35, resonance: 0.3, env_amount: 0.4, attack: 0.002, decay: 0.2, sustain: 0.6, release: 0.1, f_decay: 0.18, f_sustain: 0.1, reverb: 0, octave: -1 },
    Lead: { ...BASE, wave1: 'square', detune: 12, sub: 0, cutoff: 0.6, resonance: 0.35, env_amount: 0.2, glide: 0.04, drive: 0.2, delay: 0.25, reverb: 0.2 },
    Pad: { ...BASE, detune: 18, sub: 0, cutoff: 0.45, resonance: 0.1, env_amount: 0.15, attack: 0.6, decay: 1, sustain: 0.8, release: 1.5, f_attack: 0.8, f_decay: 1.5, f_sustain: 0.5, f_release: 1.5, reverb: 0.5, level: 0.55 },
    Pluck: { ...BASE, wave2: 'triangle', osc2: 0.4, sub: 0, cutoff: 0.3, resonance: 0.2, env_amount: 0.6, attack: 0.002, decay: 0.35, sustain: 0, release: 0.2, f_decay: 0.25, f_sustain: 0, delay: 0.25, reverb: 0.25 },
    Acid: { ...BASE, osc2: 0, sub: 0, cutoff: 0.25, resonance: 0.85, env_amount: 0.65, key_track: 0.3, velocity: 0.6, attack: 0.002, decay: 0.2, sustain: 0.5, release: 0.08, f_decay: 0.2, f_sustain: 0, glide: 0.06, drive: 0.4, reverb: 0, octave: -1 },
  };

  const pct = (v) => `${Math.round(v * 100)}%`;
  const secs = (v) => (v < 1 ? `${Math.round(v * 1000)} ms` : `${v.toFixed(2)} s`);
  const hz = (c) => {
    const f = 20 * 900 ** c;
    return f >= 1000 ? `${(f / 1000).toFixed(1)} kHz` : `${Math.round(f)} Hz`;
  };
  const signed = (v) => `${v > 0 ? '+' : ''}${Math.round(v * 100)}%`;

  function set(param, v) {
    synth[param] = v;
    onedit();
    engine.setSynthParam(param, v);
  }
  async function setAll(cfg) {
    onedit();
    const r = await engine.setSynth(cfg);
    synth = r ?? cfg;
  }
  const setChoice = (key, v) => setAll({ ...$state.snapshot(synth), [key]: v });

  // On-screen keyboard: two octaves.
  let base = $state(48);
  const keys = $derived(Array.from({ length: 25 }, (_, i) => base + i));
  const black = (n) => [1, 3, 6, 8, 10].includes(n % 12);
  const NAMES = ['C', 'C#', 'D', 'D#', 'E', 'F', 'F#', 'G', 'G#', 'A', 'A#', 'B'];
  const name = (n) => `${NAMES[n % 12]}${Math.floor(n / 12) - 1}`;
  let held = $state(new Set());
  function down(n, e) {
    e.currentTarget.setPointerCapture(e.pointerId);
    held = new Set(held).add(n);
    engine.synthNote(n, 100);
  }
  function up(n) {
    if (!held.has(n)) return;
    const h = new Set(held);
    h.delete(n);
    held = h;
    engine.synthNote(n, 0);
  }

  // Laptop keys, like most music apps: the A row plays white keys from the keyboard's lowest C,
  // the row above the black keys; Z / X move an octave down / up.
  const LAPTOP = { KeyA: 0, KeyW: 1, KeyS: 2, KeyE: 3, KeyD: 4, KeyF: 5, KeyT: 6, KeyG: 7, KeyY: 8, KeyH: 9, KeyU: 10, KeyJ: 11, KeyK: 12, KeyO: 13, KeyL: 14, KeyP: 15, Semicolon: 16, Quote: 17 };
  const typed = new Map(); // key code → the note it started (kept even if the octave changes)
  /** A key went down in this window. Returns true if the synth took it. */
  export function keyDown(e) {
    if (e.code === 'KeyZ' || e.code === 'KeyX') {
      if (!e.repeat) base = Math.min(96, Math.max(12, base + (e.code === 'KeyX' ? 12 : -12)));
      return true;
    }
    const off = LAPTOP[e.code];
    if (off === undefined) return false;
    if (e.repeat || typed.has(e.code)) return true;
    const n = base + off;
    typed.set(e.code, n);
    held = new Set(held).add(n);
    engine.synthNote(n, 100);
    return true;
  }
  /** A key came up. Returns true if it was one of the synth's. */
  export function keyUp(e) {
    const n = typed.get(e.code);
    if (n === undefined) return e.code in LAPTOP;
    typed.delete(e.code);
    if (![...typed.values()].includes(n)) up(n);
    return true;
  }
  /** Let go of every key (the window lost focus, the view changed). */
  export function releaseAll() {
    for (const n of new Set(typed.values())) up(n);
    typed.clear();
  }
  onDestroy(releaseAll);
</script>

<div class="synth">
  <div class="head">
    <b>Synth</b>
    <span class="note">Play it with the laptop keys (<kbd>A</kbd>–<kbd>'</kbd>, black keys on <kbd>W E T Y U O P</kbd>, <kbd>Z</kbd> <kbd>X</kbd> octave), the keys below, or a MIDI keyboard on channel 5.</span>
    <div class="seg" role="group" aria-label="Presets">
      {#each Object.keys(PRESETS) as name}<button onclick={() => setAll({ ...PRESETS[name] })}>{name}</button>{/each}
    </div>
  </div>

  <div class="groups">
    <div class="group">
      <span class="lab">Oscillators</span>
      <div class="row">
        <div class="seg" role="group" aria-label="Oscillator 1 wave">{#each WAVES as [w, l]}<button class:on={synth.wave1 === w} onclick={() => setChoice('wave1', w)}>{l}</button>{/each}</div>
        <div class="seg" role="group" aria-label="Oscillator 2 wave">{#each WAVES as [w, l]}<button class:on={synth.wave2 === w} onclick={() => setChoice('wave2', w)}>{l}</button>{/each}</div>
        <div class="seg" role="group" aria-label="Oscillator 2 octave">{#each [-1, 0, 1] as o}<button class:on={synth.osc2_octave === o} onclick={() => setChoice('osc2_octave', o)}>{o > 0 ? '+1' : o}</button>{/each}</div>
      </div>
      <div class="knobs">
        <Knob label="Osc 2" bind:value={synth.osc2} def={0.5} onchange={(v) => set('osc2', v)} {...lk({ kind: 'synth', param: 'osc2' })} />
        <Knob label="Detune" max={50} def={8} bind:value={synth.detune} fmt={(v) => `${Math.round(v)} ct`} onchange={(v) => set('detune', v)} {...lk({ kind: 'synth', param: 'detune' })} />
        <Knob label="Sub" bind:value={synth.sub} def={0.2} onchange={(v) => set('sub', v)} {...lk({ kind: 'synth', param: 'sub' })} />
        <Knob label="Noise" bind:value={synth.noise} def={0} onchange={(v) => set('noise', v)} {...lk({ kind: 'synth', param: 'noise' })} />
      </div>
    </div>
    <div class="group">
      <span class="lab">Filter</span>
      <div class="knobs">
        <Knob label="Cutoff" color="var(--c-hat)" bind:value={synth.cutoff} def={0.55} fmt={hz} onchange={(v) => set('cutoff', v)} {...lk({ kind: 'synth', param: 'cutoff' })} />
        <Knob label="Resonance" color="var(--c-hat)" bind:value={synth.resonance} def={0.25} onchange={(v) => set('resonance', v)} {...lk({ kind: 'synth', param: 'resonance' })} />
        <Knob label="Env" min={-1} max={1} def={0.3} bind:value={synth.env_amount} fmt={signed} onchange={(v) => set('env_amount', v)} {...lk({ kind: 'synth', param: 'env_amount' })} />
        <Knob label="Key track" bind:value={synth.key_track} def={0.5} onchange={(v) => set('key_track', v)} {...lk({ kind: 'synth', param: 'key_track' })} />
        <Knob label="Velocity" bind:value={synth.velocity} def={0.3} onchange={(v) => set('velocity', v)} {...lk({ kind: 'synth', param: 'velocity' })} />
      </div>
    </div>
    <div class="group">
      <span class="lab">Amp envelope</span>
      <div class="knobs">
        <Knob label="Attack" min={0.0005} max={4} def={0.005} bind:value={synth.attack} fmt={secs} onchange={(v) => set('attack', v)} {...lk({ kind: 'synth', param: 'attack' })} />
        <Knob label="Decay" min={0.01} max={4} def={0.3} bind:value={synth.decay} fmt={secs} onchange={(v) => set('decay', v)} {...lk({ kind: 'synth', param: 'decay' })} />
        <Knob label="Sustain" bind:value={synth.sustain} def={0.7} onchange={(v) => set('sustain', v)} {...lk({ kind: 'synth', param: 'sustain' })} />
        <Knob label="Release" min={0.01} max={6} def={0.25} bind:value={synth.release} fmt={secs} onchange={(v) => set('release', v)} {...lk({ kind: 'synth', param: 'release' })} />
      </div>
    </div>
    <div class="group">
      <span class="lab">Filter envelope</span>
      <div class="knobs">
        <Knob label="Attack" min={0.0005} max={4} def={0.005} bind:value={synth.f_attack} fmt={secs} onchange={(v) => set('f_attack', v)} {...lk({ kind: 'synth', param: 'f_attack' })} />
        <Knob label="Decay" min={0.01} max={4} def={0.35} bind:value={synth.f_decay} fmt={secs} onchange={(v) => set('f_decay', v)} {...lk({ kind: 'synth', param: 'f_decay' })} />
        <Knob label="Sustain" bind:value={synth.f_sustain} def={0.2} onchange={(v) => set('f_sustain', v)} {...lk({ kind: 'synth', param: 'f_sustain' })} />
        <Knob label="Release" min={0.01} max={6} def={0.3} bind:value={synth.f_release} fmt={secs} onchange={(v) => set('f_release', v)} {...lk({ kind: 'synth', param: 'f_release' })} />
      </div>
    </div>
    <div class="group">
      <span class="lab">Output</span>
      <div class="row">
        <div class="seg" role="group" aria-label="Octave">{#each [-2, -1, 0, 1, 2] as o}<button class:on={synth.octave === o} onclick={() => setChoice('octave', o)}>{o > 0 ? `+${o}` : o}</button>{/each}</div>
      </div>
      <div class="knobs">
        <Knob label="Glide" bind:value={synth.glide} def={0} fmt={(v) => (v < 0.001 ? 'Off' : secs(v))} onchange={(v) => set('glide', v)} {...lk({ kind: 'synth', param: 'glide' })} />
        <Knob label="Drive" color="var(--c-kick)" bind:value={synth.drive} def={0} fmt={(v) => (v < 0.01 ? 'Off' : pct(v))} onchange={(v) => set('drive', v)} {...lk({ kind: 'synth', param: 'drive' })} />
        <Knob label="Delay" color="var(--c-hat)" bind:value={synth.delay} def={0} onchange={(v) => set('delay', v)} {...lk({ kind: 'synth', param: 'delay' })} />
        <Knob label="Reverb" color="var(--c-mel)" bind:value={synth.reverb} def={0.15} onchange={(v) => set('reverb', v)} {...lk({ kind: 'synth', param: 'reverb' })} />
        <Knob label="Level" bind:value={synth.level} def={0.7} onchange={(v) => set('level', v)} {...lk({ kind: 'synth', param: 'level' })} />
      </div>
    </div>
  </div>

  <div class="kbrow">
    <button class="btn small" aria-label="Keyboard octave down" disabled={base <= 12} onclick={() => (base -= 12)}>−</button>
    <div class="kb" role="group" aria-label="Keyboard {name(base)} to {name(base + 24)}">
      {#each keys as n}
        <button class="key" class:black={black(n)} class:down={held.has(n)} aria-label={name(n)}
          onpointerdown={(e) => down(n, e)} onpointerup={() => up(n)} onpointercancel={() => up(n)}>
          {#if n % 12 === 0}<span>{name(n)}</span>{/if}
        </button>
      {/each}
    </div>
    <button class="btn small" aria-label="Keyboard octave up" disabled={base >= 96} onclick={() => (base += 12)}>+</button>
  </div>
</div>

<style>
  .synth { display: grid; gap: 14px; font-size: 13px; color: var(--mut); }
  .head { display: flex; gap: 10px 14px; align-items: center; flex-wrap: wrap; }
  .head b { color: var(--ink); font-size: 15px; }
  .note kbd { font: inherit; font-size: 12px; color: var(--ink); background: var(--well); border-radius: 5px; padding: 1px 5px; }
  .head .seg { margin-left: auto; }
  .groups { display: flex; flex-wrap: wrap; gap: 18px 28px; }
  .group { display: grid; gap: 8px; align-content: start; }
  .lab { font-size: 13px; color: var(--mut); }
  .row { display: flex; gap: 8px; flex-wrap: wrap; }
  .knobs { display: flex; gap: 10px 12px; flex-wrap: wrap; }
  .seg { display: inline-flex; background: var(--well); border-radius: 10px; padding: 3px; gap: 3px; }
  .seg button { min-height: 30px; padding: 0 9px; border: 0; border-radius: 8px; background: transparent; color: var(--mut); cursor: pointer; font-size: 12px; }
  .seg button.on { background: var(--k1); color: var(--ink); }
  .btn { min-height: 40px; padding: 0 14px; border: 0; border-radius: 10px; cursor: pointer; color: var(--ink); background: linear-gradient(var(--k1), var(--k2)); box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl); }
  .btn.small { min-height: 34px; width: 34px; padding: 0; }
  .btn:disabled { opacity: 0.4; }
  .kbrow { display: flex; gap: 10px; align-items: stretch; }
  .kb { position: relative; flex: 1; display: flex; height: 92px; touch-action: none; }
  .key { flex: 1; border: 1px solid var(--sh); border-radius: 0 0 6px 6px; background: linear-gradient(var(--ink), color-mix(in srgb, var(--ink) 88%, var(--sh))); cursor: pointer; position: relative; padding: 0; display: flex; align-items: flex-end; justify-content: center; }
  .key span { font-size: 10px; color: var(--sh); margin-bottom: 4px; }
  .key.black { flex: 0 0 0; width: 0; z-index: 1; border: 0; background: none; }
  .key.black::before { content: ''; position: absolute; left: -11px; top: 0; width: 22px; height: 58%; background: linear-gradient(#2a2c31, #111215); border-radius: 0 0 4px 4px; box-shadow: 0 2px 2px #0008; }
  .key.down { background: var(--acc); }
  .key.black.down::before { background: var(--acc); }
</style>
