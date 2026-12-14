<script>
  // Pattern editor. Line numbers flash when a line plays. Esc leaves the editor.
  let { code = $bindable(''), flashes = {}, message = '', error = false, onrun = () => {}, onhush = () => {} } = $props();

  const lines = $derived(code.split('\n'));
  let now = $state(performance.now());

  $effect(() => {
    let raf = requestAnimationFrame(function tick(t) {
      now = t;
      raf = requestAnimationFrame(tick);
    });
    return () => cancelAnimationFrame(raf);
  });

  function keydown(e) {
    // Cmd/Ctrl+Enter is handled once, by the app's window shortcut.
    if (e.key === 'Escape') {
      e.currentTarget.blur();
    } else if (e.key === 'Tab') {
      e.preventDefault();
      const t = e.currentTarget;
      t.setRangeText('  ', t.selectionStart, t.selectionEnd, 'end');
      code = t.value;
    }
  }
</script>

<div class="panel">
  <div class="head">
    <h2>Code</h2>
    <div class="row">
      <button class="btn on" onclick={onrun}>Run<span class="hint"> · ⌘↵</span></button>
      <button class="btn" onclick={onhush}>Hush</button>
    </div>
  </div>
  <div class="ed mono">
    <div class="gutter" aria-hidden="true">
      {#each lines as _, i}<span class:hit={now - (flashes[i] ?? -1e9) < 140}>{i + 1}</span>{/each}
    </div>
    <textarea bind:value={code} rows={lines.length + 1} spellcheck="false" autocomplete="off" autocapitalize="off" aria-label="Pattern code" onkeydown={keydown}></textarea>
  </div>
  <p class="msg mono" class:err={error}>{message}</p>
  <p class="guide hint">Each <code>$: "…"</code> line loops one bar. <code>A1</code> pad · <code>~</code> rest · <code>[A1 A2]</code> share a step · <code>A1*4</code> repeat · <code>&lt;A10 A11&gt;</code> alternate per bar · <code>A7?</code> maybe · <code>[A1,A9]</code> together · <code>_$:</code> mutes a line. New code starts on the next bar.</p>
</div>

<style>
  .head { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; justify-content: space-between; margin-bottom: 10px; }
  h2 { margin: 0; font-size: 20px; }
  .row { display: flex; gap: 10px; }
  .ed { display: grid; grid-template-columns: auto minmax(0, 1fr); background: #0e0f11; border-radius: 12px; box-shadow: inset 0 2px 10px #0008; font-size: 15px; line-height: 1.65; overflow: auto; max-height: 420px; }
  .ed:focus-within { box-shadow: inset 0 2px 10px #0008, 0 0 0 2px var(--ink); }
  .gutter { display: flex; flex-direction: column; padding: 14px 10px 14px 14px; color: #5d6068; text-align: right; user-select: none; }
  .gutter span { border-radius: 4px; padding: 0 4px; }
  .gutter span.hit { background: var(--acc); color: #fff; }
  textarea { border: 0; resize: none; background: transparent; color: #e8e6df; font: inherit; line-height: inherit; padding: 14px 16px 14px 6px; outline: none; white-space: pre; overflow: hidden; tab-size: 2; }
  .msg { min-height: 1.3em; margin: 10px 0 0; color: var(--sink); font-size: 13px; }
  .msg.err { color: var(--acc); }
  .guide { color: var(--mut); font-size: 14px; line-height: 1.9; }
  .guide code { font-size: 13px; background: var(--trk); color: var(--ink); padding: 2px 6px; border-radius: 5px; }
  .btn { min-height: 44px; padding: 0 14px; border: 0; border-radius: 10px; cursor: pointer; font-weight: 500; color: var(--ink); background: linear-gradient(var(--k1), var(--k2)); box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl); }
  .btn.on { background: var(--ink); color: #16171a; }
</style>
