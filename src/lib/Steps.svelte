<script>
  // 16-step row. Click toggles, drag paints, Shift+click fills all (or clears if all are on).
  let { steps = 0, current = -1, color = 'var(--ink)', onchange = (bits, label) => {} } = $props();

  let paint = null; // value being painted during a drag, or null
  const on = (i) => ((steps >> i) & 1) === 1;

  function down(e, i) {
    if (e.button !== 0) return;
    e.preventDefault();
    if (e.shiftKey) {
      const full = steps === 0xffff;
      onchange(full ? 0 : 0xffff, full ? 'clear all steps' : 'fill all steps');
      return;
    }
    paint = !on(i);
    onchange(paint ? steps | (1 << i) : steps & ~(1 << i), 'steps');
  }
  function enter(i) {
    if (paint === null || on(i) === paint) return;
    onchange(paint ? steps | (1 << i) : steps & ~(1 << i), 'steps');
  }
  function key(e, i) {
    if (e.key !== 'Enter') return;
    e.preventDefault();
    onchange(steps ^ (1 << i), 'steps');
  }
</script>

<svelte:window onpointerup={() => (paint = null)} onpointercancel={() => (paint = null)} />

<div class="steps" style="--c:{color}">
  {#each Array.from({ length: 16 }, (_, i) => i) as i}
    <button class="st" class:on={on(i)} class:now={current === i} aria-label="Step {i + 1}" aria-pressed={on(i)}
      onpointerdown={(e) => down(e, i)} onpointerenter={() => enter(i)} onkeydown={(e) => key(e, i)}></button>
  {/each}
</div>

<style>
  .steps { display: grid; grid-template-columns: repeat(16, minmax(0, 1fr)); gap: 4px; }
  .st { height: 40px; border: 0; border-radius: 6px; cursor: pointer; touch-action: none; background: var(--e1); box-shadow: 0 2px 0 var(--sh); }
  .st:nth-child(4n + 1) { background: var(--p2); }
  .st.on { background: var(--c); }
  .st.now { outline: 2px solid var(--ink); outline-offset: -2px; }
</style>
