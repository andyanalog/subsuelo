<script>
  // The selected pad's sample: drag the flags to trim where it starts and ends.
  import * as engine from './engine.js';

  let { pad = 0, info, active = false, onchange = () => {} } = $props();

  const H = 96;
  let canvas;
  let width = $state(0);
  let peaks = $state([]);
  let drag = null;
  let start = $state(0);
  let end = $state(1);
  let playT0 = 0;
  let wasActive = false;
  let raf = 0;
  let head = $state(-1);

  $effect(() => {
    start = info?.start ?? 0;
    end = info?.end ?? 1;
  });

  // Fetch peaks when the pad, its sample or the width changes.
  $effect(() => {
    const key = `${pad}|${info?.name}|${info?.seconds}|${width}`;
    if (!width) return;
    let stale = false;
    engine.waveform(pad, Math.round(width)).then((p) => {
      if (!stale) peaks = p ?? [];
    });
        return () => {
      stale = true;
      void key;
    };
  });

  // Playhead: estimated from when the pad lit up, its length and pitch.
  $effect(() => {
    if (active && !wasActive) {
      playT0 = performance.now();
      cancelAnimationFrame(raf);
      const tick = () => {
        if (!info?.seconds) return;
        const rate = 2 ** ((info.pitch || 0) / 12);
        const span = Math.max(1e-3, end - start);
        let f = ((performance.now() - playT0) / 1000) * rate / info.seconds / span;
        if (info.mode === 'loop') f %= 1;
        head = f > 1 ? -1 : info.reverse ? end - f * span : start + f * span;
        if (head >= 0) raf = requestAnimationFrame(tick);
      };
      tick();
    }
    if (!active && wasActive && info?.mode !== 'oneshot') head = -1;
    wasActive = active;
  });

  $effect(() => {
    const ctx = canvas?.getContext('2d');
    if (!ctx || !width) return;
    const r = devicePixelRatio || 1;
    canvas.width = Math.round(width * r);
    canvas.height = H * r;
    ctx.setTransform(r, 0, 0, r, 0, 0);
    const cs = getComputedStyle(canvas);
    const ink = cs.getPropertyValue('--sink').trim();
    const acc = cs.getPropertyValue('--acc').trim();
    ctx.clearRect(0, 0, width, H);
    if (!peaks.length) return;
    const a = start * width;
    const e = end * width;
    for (let i = 0; i < peaks.length; i++) {
      const h = Math.max(1, peaks[i] * (H - 14));
      ctx.globalAlpha = i >= a && i <= e ? 1 : 0.25;
      ctx.fillStyle = ink;
      ctx.fillRect(i, (H - h) / 2, 1, h);
    }
    ctx.globalAlpha = 1;
    ctx.fillStyle = acc;
    ctx.fillRect(a - 1, 0, 2, H);
    ctx.fillRect(a - 1, 0, 9, 7);
    ctx.fillRect(e - 1, 0, 2, H);
    ctx.fillRect(e - 8, H - 7, 9, 7);
    if (head >= 0) {
      ctx.fillStyle = ink;
      ctx.fillRect(head * width - 1, 0, 2, H);
    }
  });

  const frac = (ev) => Math.min(1, Math.max(0, (ev.clientX - canvas.getBoundingClientRect().left) / width));
  function down(ev) {
    if (!peaks.length) return;
    const f = frac(ev);
    drag = Math.abs(f - start) <= Math.abs(f - end) ? 'start' : 'end';
    ev.currentTarget.setPointerCapture(ev.pointerId);
    move(ev);
  }
  function move(ev) {
    if (!drag) return;
    const f = frac(ev);
    if (drag === 'start') start = Math.min(f, end - 0.002);
    else end = Math.max(f, start + 0.002);
  }
  function up() {
    if (!drag) return;
    drag = null;
    onchange(start, end);
  }
  const fmt = (s) => (s >= 60 ? `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}` : `${s.toFixed(s < 10 ? 2 : 1)} s`);
</script>

<div class="wave" bind:clientWidth={width}>
  <canvas bind:this={canvas} style="height: {H}px" onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up}
    ondblclick={() => { start = 0; end = 1; onchange(0, 1); }} aria-label="Waveform: drag the flags to trim"></canvas>
  {#if !peaks.length}<span class="empty">Empty pad. Drop an audio file here or on a pad.</span>{/if}
  {#if info?.seconds}<span class="len">{fmt(info.seconds * (end - start))}{start > 0 || end < 1 ? ` of ${fmt(info.seconds)}` : ''}</span>{/if}
</div>

<style>
  .wave { position: relative; margin-top: 10px; }
  canvas { display: block; width: 100%; cursor: ew-resize; touch-action: none; }
  .empty { position: absolute; inset: 0; display: grid; place-items: center; opacity: 0.6; font-size: 13px; pointer-events: none; }
  .len { position: absolute; right: 0; top: -2px; font-size: 11px; opacity: 0.7; pointer-events: none; }
</style>
