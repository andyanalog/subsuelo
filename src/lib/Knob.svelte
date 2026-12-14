<script>
  // Drag up/down or use arrow keys. Double-click resets.
    // In MIDI learn mode a click arms the knob instead (`onlearn`); `mapped` labels its CC.
  // `origin`: where the lit arc starts (default the minimum; 0 dB or the middle for bipolar knobs).
  let { label, value = $bindable(0), min = 0, max = 1, def = 0, step = 0, origin = undefined, fmt = (v) => `${Math.round(v * 100)}%`, color = 'var(--ink)', onchange = () => {},
    learn = false, armed = false, mapped = '', onlearn = () => {} } = $props();

    const frac = $derived((value - min) / (max - min));
  const of = $derived(origin === undefined ? 0 : (origin - min) / (max - min));
  const arcA = $derived(Math.min(of, frac) * 270);
  const arcB = $derived(Math.max(of, frac) * 270);
  let startY = 0;
  let startV = 0;

  function set(v) {
    v = Math.min(max, Math.max(min, v));
    if (step) v = Math.round(v / step) * step;
    if (v !== value) {
      value = v;
      onchange(v);
    }
  }
  function down(e) {
    if (learn) { e.preventDefault(); onlearn(); return; }
    e.currentTarget.setPointerCapture(e.pointerId);
    startY = e.clientY;
    startV = value;
  }
  function move(e) {
    if (e.currentTarget.hasPointerCapture(e.pointerId)) set(startV + ((startY - e.clientY) / 160) * (max - min));
  }
  function key(e) {
    const s = step || (max - min) / 40;
    if (e.key === 'ArrowUp' || e.key === 'ArrowRight') { set(value + s); e.preventDefault(); }
    if (e.key === 'ArrowDown' || e.key === 'ArrowLeft') { set(value - s); e.preventDefault(); }
  }
</script>

<div class="kn" class:learn class:armed style="--a:{arcA}deg; --p:{arcB}deg; --kc:{color}">
  <div class="kw">
    <div class="knob" role="slider" tabindex="0" aria-label={label} aria-valuemin={min} aria-valuemax={max} aria-valuenow={value} aria-valuetext={fmt(value)}
      onpointerdown={down} onpointermove={move} ondblclick={() => set(def)} onkeydown={key}>
      <i style="transform: rotate({frac * 270 - 135}deg)"></i>
    </div>
  </div>
  <span>{label}</span>
  <em>{fmt(value)}</em>
  {#if mapped}<small class="cc mono" title="MIDI controller mapped to this knob">{mapped}</small>{/if}
</div>

<style>
  .kn { position: relative; display: grid; justify-items: center; gap: 3px; width: 64px; font-size: 13px; color: var(--mut); }
  em { font-style: normal; color: var(--ink); font-variant-numeric: tabular-nums; white-space: nowrap; }
  .kw { width: 60px; height: 60px; border-radius: 50%; padding: 5px; background: conic-gradient(from 225deg, var(--trk) 0 var(--a), var(--kc) var(--a) var(--p), var(--trk) var(--p) 270deg, transparent 270deg); }
  .knob { width: 50px; height: 50px; border-radius: 50%; position: relative; cursor: ns-resize; touch-action: none; background: radial-gradient(circle at 38% 30%, var(--kn1), var(--kn2) 68%); box-shadow: 0 3px 4px #0007, inset 0 1px 0 var(--hl); }
  .knob:focus-visible { outline: 2px solid var(--ink); outline-offset: 3px; }
  .learn .kw { outline: 2px dashed var(--mut); outline-offset: 3px; cursor: pointer; }
  .learn .knob { cursor: pointer; }
  .armed .kw { outline: 2px solid var(--acc); animation: blink 0.8s steps(2) infinite; }
  @keyframes blink { 50% { outline-color: transparent; } }
  .cc { position: absolute; top: -6px; right: -2px; font-size: 10px; padding: 1px 4px; border-radius: 5px; background: var(--acc); color: var(--accink); }
  i { position: absolute; left: calc(50% - 1.5px); top: 5px; width: 3px; height: 13px; border-radius: 2px; background: var(--ink); transform-origin: 1.5px 20px; }
</style>
