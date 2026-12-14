<script>
  // Performance: how much of each audio block's time the engine uses, dropouts, voices, memory.
  let { status, audio = null, memory = 0, bankMb = [0, 0, 0, 0] } = $props();

  const SECONDS = 30;
  const STEP_MS = 100;
  const N = (SECONDS * 1000) / STEP_MS;
  let hist = $state(new Array(N).fill(0));
  let windowMax = 0;
  let peakVoices = $state(0);
  let lastXruns = -1;
  let dropoutAt = $state(null);
  let now = $state(Date.now());
  let canvas;
  let width = $state(0);

  // Collect the worst block of every 100 ms.
  $effect(() => {
    windowMax = Math.max(windowMax, status.load_max ?? status.load ?? 0);
    peakVoices = Math.max(peakVoices, status.voices ?? 0);
    if (lastXruns >= 0 && status.xruns > lastXruns) dropoutAt = Date.now();
    lastXruns = status.xruns;
  });
  $effect(() => {
    const t = setInterval(() => {
      hist = [...hist.slice(1), windowMax];
      windowMax = 0;
      now = Date.now();
    }, STEP_MS);
    return () => clearInterval(t);
  });

  const peak = $derived(Math.max(...hist));
  const avg = $derived(hist.reduce((a, b) => a + b, 0) / N);
  const pct = (v) => `${Math.round(v * 100)}%`;
  const level = (v) => (v >= 0.9 ? 'bad' : v >= 0.6 ? 'warn' : 'ok');
  const ago = $derived(dropoutAt ? Math.round((now - dropoutAt) / 1000) : null);

  $effect(() => {
    const ctx = canvas?.getContext('2d');
    if (!ctx || !width) return;
    const H = 70;
    const r = devicePixelRatio || 1;
    canvas.width = Math.round(width * r);
    canvas.height = H * r;
    ctx.setTransform(r, 0, 0, r, 0, 0);
    const cs = getComputedStyle(canvas);
    const ink = cs.getPropertyValue('--sink').trim();
    const acc = cs.getPropertyValue('--acc').trim();
    const trk = cs.getPropertyValue('--trk').trim();
    ctx.clearRect(0, 0, width, H);
    // Budget lines at 50% and 100%.
    ctx.fillStyle = trk;
    ctx.fillRect(0, H * 0.5, width, 1);
    ctx.fillStyle = acc;
    ctx.globalAlpha = 0.5;
    ctx.fillRect(0, 0, width, 1);
    ctx.globalAlpha = 1;
    const w = width / N;
    for (let i = 0; i < N; i++) {
      const v = Math.min(1, hist[i]);
      const h = Math.max(1, v * H);
      ctx.fillStyle = hist[i] >= 0.9 ? acc : ink;
      ctx.fillRect(i * w, H - h, Math.max(1, w - 0.5), h);
    }
  });
</script>

<div class="perf">
  <div class="head">
    <b>Performance</b>
    <span class="note">Each bar: the heaviest audio block in 100 ms, as a share of the time it has (100% = a dropout).</span>
  </div>
  <div class="graph" bind:clientWidth={width}><canvas bind:this={canvas} style="height: 70px" aria-label="Audio load over the last 30 seconds"></canvas></div>
  <div class="stats mono">
    <span class={level(status.load ?? 0)}>Now <b>{pct(status.load ?? 0)}</b></span>
    <span>Average <b>{pct(avg)}</b></span>
    <span class={level(peak)}>Peak (30 s) <b>{pct(peak)}</b></span>
    <span class:bad={status.xruns > 0}>Dropouts <b>{status.xruns}</b>{#if ago != null}<i>{` · last ${ago} s ago`}</i>{/if}</span>
    <span>Voices <b>{status.voices}</b>/64 <i>{` · most ${peakVoices}`}</i></span>
    {#if audio}<span>Buffer <b>{audio.buffer}</b> · to speakers <b>{(status.latency_ms ?? 0).toFixed(1)} ms</b></span>{/if}
  </div>
  <div class="stats mono">
    <span>Samples <b>{memory.toFixed(1)} MB</b></span>
    {#each ['A', 'B', 'C', 'D'] as b, i}<span>{b} <b>{(bankMb[i] ?? 0).toFixed(1)} MB</b></span>{/each}
  </div>
  {#if peak >= 0.9}<p class="note bad">Close to the limit: raise the buffer in Settings, or use fewer voices and effects.</p>{/if}
</div>

<style>
  .perf { display: grid; gap: 10px; font-size: 13px; color: var(--mut); }
  .head { display: flex; gap: 10px; align-items: baseline; flex-wrap: wrap; }
  .head b { color: var(--ink); font-size: 15px; }
  .graph { background: var(--well); border-radius: 10px; padding: 8px; }
  canvas { display: block; width: 100%; }
  .stats { display: flex; gap: 8px 18px; flex-wrap: wrap; }
  .stats b { color: var(--ink); font-weight: 600; }
  .stats i { font-style: normal; }
  .warn b { color: var(--c-snare); }
  .bad, .bad b { color: var(--acc); }
  .note { margin: 0; }
</style>
