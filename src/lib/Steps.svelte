<script>
  // Step row: 16 steps (one bar, repeating) or 32 (two bars, shown as two rows).
  // Steps mode: click toggles, drag paints, Shift+click fills all (or clears if all are on).
  // Velocity mode: drag up/down on steps to set how hard each one hits (top = full); an empty
  // step turns on at the height you click.
  // A lit step fills from the bottom by its velocity in both modes.
  let {
    steps = 0,
    len = 16,
    vel = [],
    current = -1,
    color = 'var(--ink)',
    onchange = (bits, label, extra) => {},
  } = $props();

  const FULL = 10;
  let velMode = $state(false);
  let paint = null; // steps mode: value being painted during a drag
  let drawing = false; // velocity mode: drawing levels

  const n = $derived(len === 32 ? 32 : 16);
  const all = $derived(n === 32 ? 0xffffffff : 0xffff);
  const on = (i) => ((steps >>> i) & 1) === 1;
  const level = (i) => Math.min(FULL, Math.max(1, vel[i] ?? FULL));
  const levels = () => Array.from({ length: 32 }, (_, i) => level(i));
  // The step playing now, for this pad's length.
  const now = $derived(current < 0 ? -1 : n === 32 ? current % 32 : current % 16);

  const bit = (i) => (1 << i) >>> 0;
  const withStep = (i, value) => (value ? (steps | bit(i)) >>> 0 : (steps & ~bit(i)) >>> 0);

  function setLen(next) {
    if (next === n) return;
    if (next === 32) {
      // Bar 2 starts as a copy of bar 1, so the pad doesn't go quiet every other bar.
      const v = levels();
      for (let i = 0; i < 16; i++) v[i + 16] = v[i];
      onchange(((steps & 0xffff) | ((steps & 0xffff) << 16)) >>> 0, 'two bars of steps', { len: 32, vel: v });
    } else {
      onchange((steps & 0xffff) >>> 0, 'one bar of steps', { len: 16 });
    }
  }

  // Velocity from the pointer's height in a step: top = full, bottom = 1.
  function levelAt(e) {
    const r = e.currentTarget.getBoundingClientRect();
    const f = 1 - (e.clientY - r.top) / r.height;
    return Math.min(FULL, Math.max(1, Math.round(f * FULL + 0.5)));
  }
  function setLevel(e, i) {
    const v = levels();
    v[i] = levelAt(e);
    onchange(withStep(i, true), 'step velocity', { vel: v });
  }

  function down(e, i) {
    if (e.button !== 0) return;
    e.preventDefault();
    if (velMode) {
      drawing = true;
      setLevel(e, i);
      return;
    }
    if (e.shiftKey) {
      const full = (steps >>> 0) === all >>> 0;
      onchange(full ? 0 : all >>> 0, full ? 'clear all steps' : 'fill all steps');
      return;
    }
    paint = !on(i);
    onchange(withStep(i, paint), 'steps');
  }
  function move(e, i) {
    if (drawing && e.buttons & 1) setLevel(e, i);
  }
  function enter(e, i) {
    if (drawing) return move(e, i);
    if (paint === null || on(i) === paint) return;
    onchange(withStep(i, paint), 'steps');
  }
  function key(e, i) {
    if (e.key === 'Enter') {
      e.preventDefault();
      onchange(withStep(i, !on(i)), 'steps');
    } else if (on(i) && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) {
      e.preventDefault();
      const v = levels();
      v[i] = Math.min(FULL, Math.max(1, v[i] + (e.key === 'ArrowUp' ? 1 : -1)));
      onchange(steps >>> 0, 'step velocity', { vel: v });
    }
  }
  const stop = () => {
    paint = null;
    drawing = false;
  };
</script>

<svelte:window onpointerup={stop} onpointercancel={stop} />

<div class="wrap" style="--c:{color}">
  <div class="tools">
    <div class="seg" role="group" aria-label="Number of steps">
      <button class:on={n === 16} aria-pressed={n === 16} title="One bar, repeating" onclick={() => setLen(16)}>16</button>
      <button class:on={n === 32} aria-pressed={n === 32} title="Two bars (bar 2 starts as a copy of bar 1)" onclick={() => setLen(32)}>32</button>
    </div>
    <button class="mode" class:on={velMode} aria-pressed={velMode} title="Drag up and down on the steps to set how hard each one hits" onclick={() => (velMode = !velMode)}>Velocity</button>
  </div>
  {#each n === 32 ? [0, 1] : [0] as bar}
    <div class="steps" class:vel={velMode} role="group" aria-label={n === 32 ? `Bar ${bar + 1}` : 'Steps'}>
      {#each Array.from({ length: 16 }, (_, k) => bar * 16 + k) as i}
        <button class="st" class:on={on(i)} class:now={now === i} class:beat={i % 4 === 0}
          style="--v:{on(i) ? level(i) / FULL : 0}"
          aria-label="Step {i + 1}{on(i) && level(i) < FULL ? `, velocity ${level(i) * 10}%` : ''}" aria-pressed={on(i)}
          onpointerdown={(e) => down(e, i)} onpointerenter={(e) => enter(e, i)} onpointermove={(e) => move(e, i)} onkeydown={(e) => key(e, i)}></button>
      {/each}
    </div>
  {/each}
</div>

<style>
  .wrap { display: grid; gap: 6px; }
  .tools { display: flex; gap: 8px; align-items: center; }
  .seg { display: inline-flex; background: var(--well); border-radius: 10px; padding: 3px; gap: 3px; }
  .seg button, .mode { min-height: 28px; padding: 0 10px; border: 0; border-radius: 8px; background: transparent; color: var(--mut); cursor: pointer; font: 600 12px ui-monospace, monospace; }
  .seg button.on { background: var(--k1); color: var(--ink); }
  .mode { background: var(--well); }
  .mode.on { background: var(--kon); color: var(--konk); }
  .steps { display: grid; grid-template-columns: repeat(16, minmax(0, 1fr)); gap: 4px; }
  .st { position: relative; height: 40px; border: 0; border-radius: 6px; cursor: pointer; touch-action: none; background: var(--e1); box-shadow: 0 2px 0 var(--sh); overflow: hidden; }
  .st.beat { background: var(--p2); }
  /* A lit step fills from the bottom by its velocity. */
  .st.on::after { content: ''; position: absolute; inset: auto 0 0 0; height: calc(var(--v) * 100%); background: var(--c); }
  .steps.vel .st { cursor: ns-resize; }
  .steps.vel .st.on::before { content: ''; position: absolute; inset: 0; background: var(--c); opacity: 0.18; }
  .st.now { outline: 2px solid var(--ink); outline-offset: -2px; }
</style>
