<script>
  import { shortcut } from './platform.js';
  // The code view: session block on top (kept in step with the pads), patterns below.
  // Cmd/Ctrl+Enter runs, Cmd/Ctrl+. hushes, Esc leaves the editor.
    import { onMount } from 'svelte';
  import * as engine from './engine.js';
  import { createEditor, flash as flashKeys, refresh, setSessionBlock, setText as replaceText } from './codemirror.js';

  let { code = $bindable(''), message = '', error = false, categories = [], step = -1, size = 15, onrun = () => {}, onhush = () => {}, visuals = $bindable(true) } = $props();

  // Background visuals (as in the web version): 40 spectrum bars and the waveform,
    // drawn at the screen's full resolution (Retina) behind the code. Off = nothing sent, nothing drawn.
  let canvas = $state();
  let scope = null;
  let raf = 0;
  let colors = { at: 0, acc: '', ink: '' };
  
  function paint() {
    raf = 0;
    if (!canvas) return;
        const w = canvas.clientWidth, h = canvas.clientHeight;
    const dpr = window.devicePixelRatio || 1;
    if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(h * dpr);
    }
    const g = canvas.getContext('2d');
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, w, h);
    if (!scope || !w || !h) return;
    const now = performance.now();
    if (now - colors.at > 500) {
      const cs = getComputedStyle(canvas);
      colors = { at: now, acc: cs.getPropertyValue('--acc').trim(), ink: cs.getPropertyValue('--cink').trim() };
    }
    const n = scope.bands.length, bw = w / n;
    g.fillStyle = colors.acc;
    g.globalAlpha = 0.14;
    for (let i = 0; i < n; i++) {
            // Snap bar edges to device pixels so they stay crisp.
      const x0 = Math.round((i * bw + 2) * dpr) / dpr, x1 = Math.round(((i + 1) * bw - 2) * dpr) / dpr;
      const top = Math.round((h - scope.bands[i] * h * 0.55) * dpr) / dpr;
      g.fillRect(x0, top, x1 - x0, h - top);
    }
    g.globalAlpha = 0.3;
    g.strokeStyle = colors.ink;
        g.lineWidth = 1.5;
    g.lineJoin = 'round';
    g.beginPath();
    const wv = scope.wave;
    for (let i = 0; i < wv.length; i++) {
      const x = (i / (wv.length - 1)) * w, y = h * 0.42 + wv[i] * h * 0.22;
      i ? g.lineTo(x, y) : g.moveTo(x, y);
    }
    g.stroke();
    g.globalAlpha = 1;
  }
  $effect(() => {
    if (!visuals) return;
    engine.setVisuals(true);
    let quiet = 0;
        const off = engine.onScope((s) => {
      scope = s;
      quiet = 0;
      if (!raf) raf = requestAnimationFrame(paint);
    });
    // Nothing for a while (stopped, silent): fade out instead of freezing the last frame.
    const t = setInterval(() => {
      if (!scope) return;
      if (++quiet > 1) { scope = null; if (!raf) raf = requestAnimationFrame(paint); }
    }, 250);
    
    return () => {
            off();
      clearInterval(t);
      engine.setVisuals(false);
      scope = null;
      cancelAnimationFrame(raf); raf = 0;
      paint();
    };
  });

  let host;
  let view;
  const ctx = {
    step: -1,
    category: (i) => categories[i],
    playing: () => true,
  };

  onMount(() => {
    view = createEditor(host, {
      doc: code,
      ctx,
      onchange: (text) => (code = text),
      onrun: () => onrun(),
      onhush: () => onhush(),
    });
    return () => view.destroy();
  });

  // Redraw when pad colors or the step cursor move.
  $effect(() => {
    const key = `${step}|${categories.join()}`;
    ctx.step = step;
    if (view && key !== view._ctxKey) {
      view._ctxKey = key;
      view.dispatch({ effects: refresh.of(null) });
    }
  });

  /** Light up tokens that just played. */
  export function flash(keys) {
    if (view) flashKeys(view, keys);
  }
  /** Put the generated session block at the top. */
  export function setSession(block) {
    if (view) setSessionBlock(view, block);
  }
    export function setText(text) {
    if (view) replaceText(view, text);
  }
  export function focus() {
    view?.focus();
  }
</script>

<div class="panel">
  <div class="head">
    <h2>Code</h2>
    <div class="row">
      <button class="btn on" onclick={onrun}>Run<span class="hint"> · {shortcut('↵')}</span></button>
            <button class="btn" onclick={onhush}>Hush<span class="hint"> · {shortcut('.')}</span></button>
      <button class="btn" class:lit={visuals} aria-pressed={visuals} title="Spectrum and waveform behind the code" onclick={() => (visuals = !visuals)}>Visuals</button>
    </div>
  </div>
    <div class="edwrap">
    {#if visuals}<canvas class="viz" bind:this={canvas} aria-hidden="true"></canvas>{/if}
    <div class="ed mono" style="font-size: {size}px" bind:this={host}></div>
  </div>
  <p class="msg mono" class:err={error} role="status">{message}</p>
  <p class="guide hint">
    The <code>// session</code> block mirrors the pads: edit it and run to change them. Each <code>$: "…"</code> line loops one bar. <code>A1</code> pad · <code>~</code> rest ·
    <code>[A1 A2]</code> share a step · <code>A1*4</code> repeat · <code>&lt;A10 A11&gt;</code> alternate per bar · <code>A7?</code> maybe · <code>[A1,A9]</code> together ·
        <code>_$:</code> mutes a line. <code>$: synth "c3 e3 [c4,eb4]"</code> plays the synth: notes <code>c4</code> (middle C), <code>f#3</code>, <code>eb2</code> or MIDI numbers, each lasting its slot. New code starts on the next bar.
  </p>
</div>

<style>
  .head { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; justify-content: space-between; margin-bottom: 10px; }
  h2 { margin: 0; font-size: 20px; }
  .row { display: flex; gap: 10px; }
    .edwrap { position: relative; background: var(--cbg); border-radius: 12px; }
  .viz { position: absolute; inset: 0; width: 100%; height: 100%; pointer-events: none; border-radius: 12px; }
  .btn.lit { box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl), inset 0 0 0 2px var(--acc); }
  .ed { position: relative; background: transparent; color: var(--cink); border-radius: 12px; box-shadow: inset 0 2px 10px #0008; font-size: 15px; overflow: hidden; }
  .ed:focus-within { box-shadow: inset 0 2px 10px #0008, 0 0 0 2px var(--ink); }
  .ed :global(.cm-editor) { max-height: var(--code-h, 440px); min-height: var(--code-min, 0); background: transparent; color: inherit; }
  .ed :global(.cm-editor.cm-focused) { outline: none; }
  .ed :global(.cm-scroller) { font-family: ui-monospace, 'SF Mono', 'JetBrains Mono', Menlo, monospace; line-height: 1.65; padding: 8px 0; }
  .ed :global(.cm-content) { caret-color: var(--cink); padding-right: 16px; }
  .ed :global(.cm-cursor) { border-left-color: var(--cink); }
  .ed :global(.cm-gutters) { background: transparent; border: 0; color: var(--com); padding-left: 6px; }
  .ed :global(.cm-activeLine), .ed :global(.cm-activeLineGutter) { background: color-mix(in srgb, var(--cink) 5%, transparent); }
  .ed :global(.cm-selectionBackground), .ed :global(.cm-focused .cm-selectionBackground) { background: color-mix(in srgb, var(--cink) 22%, transparent) !important; }
  .ed :global(.cm-com) { color: var(--com); }
  .ed :global(.cm-head) { color: var(--com); font-weight: 600; }
  .ed :global(.cm-muted) { color: var(--com); opacity: 0.7; }
  .ed :global(.cm-kw), .ed :global(.cm-fn) { color: var(--fn); }
  .ed :global(.cm-num), .ed :global(.cm-str) { color: var(--num); }
  .ed :global(.cm-op) { color: var(--com); }
  .ed :global(.cm-pad) { color: var(--codepad, var(--c)); font-weight: 600; }
  .ed :global(.cm-hit) { background: var(--hitbg, var(--acc)); color: var(--hitink, var(--accink)) !important; border-radius: 3px; }
  .ed :global(.cm-now) { background: var(--hitbg, var(--c)); color: var(--hitink, var(--onc)) !important; border-radius: 2px; }
  .ed :global(.cat-kick) { --c: var(--c-kick); }
  .ed :global(.cat-snare) { --c: var(--c-snare); }
  .ed :global(.cat-hat) { --c: var(--c-hat); }
  .ed :global(.cat-mel) { --c: var(--c-mel); }
  .ed :global(.cat-fx) { --c: var(--c-fx); }
  .ed :global(.cat-rec) { --c: var(--c-rec); }
  .msg { min-height: 1.3em; margin: 10px 0 0; color: var(--sink); font-size: 13px; }
  .msg.err { color: var(--acc); }
  .guide { color: var(--mut); font-size: 14px; line-height: 1.9; }
  .guide code { font-size: 13px; background: var(--trk); color: var(--ink); padding: 2px 6px; border-radius: 5px; }
  .btn { min-height: 44px; padding: 0 14px; border: 0; border-radius: 10px; cursor: pointer; font-weight: 500; color: var(--ink); background: linear-gradient(var(--k1), var(--k2)); box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl); }
  .btn.on { background: var(--kon); color: var(--konk); }
</style>
