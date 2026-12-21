<script>
  // MIDI ports, what to send, clock follow, offset and learn mode.
  import * as engine from './engine.js';

  let { settings = $bindable(), learn = $bindable(false), mappings = [], activity = 0, error = '', onclear = () => {}, describe = (t) => t.kind } = $props();

  let ports = $state({ inputs: [], outputs: [], virtual_ports: true });
  let lit = $state(false);

  async function refresh() {
    const p = await engine.midiPorts().catch(() => null);
    if (p) ports = p;
  }
  $effect(() => { refresh(); });
  $effect(() => {
    if (!activity) return;
    lit = true;
    const t = setTimeout(() => (lit = false), 120);
    return () => clearTimeout(t);
  });

  function update(patch) {
    settings = { ...settings, ...patch };
  }
</script>

<div class="midi">
  <div class="head">
    <b>MIDI</b>
    <i class="led" class:lit title="MIDI input activity"></i>
    {#if ports.virtual_ports}<span class="note">Other apps see a port called <b>Subsuelo</b>.</span>{:else}<span class="note">Windows can’t make a port for other apps by itself: to reach Ableton, create one in the free loopMIDI app, then choose it below as the output (and in Ableton as an input).</span>{/if}
    <button class="btn small" onclick={refresh}>Rescan</button>
  </div>

  <div class="grid">
    <label>Input
      <select value={settings.input ?? ''} onchange={(e) => update({ input: e.currentTarget.value || null })}>
        <option value="">None</option>
        {#each ports.inputs as name}<option value={name}>{name}</option>{/each}
        {#if settings.input && !ports.inputs.includes(settings.input)}<option value={settings.input}>{settings.input} (not found)</option>{/if}
      </select>
    </label>
    <label>Output
      <select value={settings.output ?? ''} onchange={(e) => update({ output: e.currentTarget.value || null })}>
        <option value="">None</option>
        {#each ports.outputs as name}<option value={name}>{name}</option>{/each}
        {#if settings.output && !ports.outputs.includes(settings.output)}<option value={settings.output}>{settings.output} (not found)</option>{/if}
      </select>
    </label>
    <label class="offset">Output offset <b class="mono">{settings.offset_ms > 0 ? '+' : ''}{settings.offset_ms} ms</b>
      <input type="range" min="-50" max="50" step="1" value={settings.offset_ms} oninput={(e) => update({ offset_ms: Number(e.currentTarget.value) })} ondblclick={() => update({ offset_ms: 0 })} />
    </label>
  </div>

  <div class="row">
    <button class="btn" class:on={settings.send_notes} onclick={() => update({ send_notes: !settings.send_notes })}>Send notes</button>
    <button class="btn" class:on={settings.send_clock} onclick={() => update({ send_clock: !settings.send_clock })}>Send clock</button>
    <button class="btn" class:on={settings.follow_clock} onclick={() => update({ follow_clock: !settings.follow_clock })}>Follow clock</button>
    <button class="btn learn" class:on={learn} onclick={() => (learn = !learn)}>{learn ? 'Done learning' : 'MIDI learn'}</button>
  </div>
  {#if learn}<p class="note">Click a knob, then move a control on your MIDI device.</p>{/if}
  {#if error}<p class="note err">{error}</p>{/if}

  {#if mappings.length}
    <ul class="maps mono">
      {#each mappings as m, i}
        <li><span>Ch {m.channel + 1} · CC {m.cc}</span><span>→ {describe(m.target)}</span><button class="x" aria-label="Remove mapping" onclick={() => onclear(i)}>×</button></li>
      {/each}
    </ul>
  {/if}
  <p class="note hint">Banks A–D send and receive on channels 1–4; pads 1–16 are notes 36–51 (C1–D#2), like an Ableton Drum Rack.</p>
</div>

<style>
  .midi { display: grid; gap: 12px; font-size: 13px; color: var(--mut); }
  .head { display: flex; gap: 10px; align-items: center; }
  .head > b { color: var(--ink); font-size: 15px; }
  .head .btn { margin-left: auto; }
  .led { width: 8px; height: 8px; border-radius: 50%; background: var(--trk); }
  .led.lit { background: var(--sink); box-shadow: 0 0 8px var(--sink); }
  .grid { display: grid; grid-template-columns: 1fr 1fr 1fr; gap: 12px; }
  @media (max-width: 900px) { .grid { grid-template-columns: 1fr; } }
  label { display: grid; gap: 6px; }
  select { min-height: 40px; border: 0; border-radius: 10px; padding: 0 10px; background: var(--well); color: var(--ink); box-shadow: inset 0 1px 3px #0006; }
  .offset b { color: var(--ink); font-weight: 500; margin-left: 4px; }
  input[type='range'] { accent-color: var(--ink); min-height: 40px; }
  .row { display: flex; flex-wrap: wrap; gap: 10px; }
  .btn { min-height: 40px; padding: 0 14px; border: 0; border-radius: 10px; cursor: pointer; font-weight: 500; background: linear-gradient(var(--k1), var(--k2)); box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl); }
  .btn.on { background: var(--kon); color: var(--konk); }
  .btn.learn.on { background: var(--acc); color: var(--accink); }
  .btn.small { min-height: 32px; padding: 0 10px; }
  .note { margin: 0; }
  .err { color: var(--acc); }
  .maps { list-style: none; margin: 0; padding: 0; display: grid; gap: 4px; }
  .maps li { display: flex; gap: 12px; align-items: center; background: var(--well); padding: 4px 6px 4px 10px; border-radius: 8px; color: var(--ink); }
  .maps li span:first-child { color: var(--mut); min-width: 110px; }
  .x { margin-left: auto; border: 0; background: none; color: var(--mut); font-size: 18px; cursor: pointer; width: 28px; height: 28px; }
</style>
