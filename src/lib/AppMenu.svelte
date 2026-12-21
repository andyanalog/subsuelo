<script>
  import { shortcut } from './platform.js';
  // The ☰ menu: project file actions, panels (Synth, Inputs), colors, settings and help, out of the header.
  // Keyboard: Enter/Space/↓ opens, ↑↓ move, Home/End, Esc closes; click outside closes.
  let {
    file = true,
    recent = [],
    skins = [],
    skin = $bindable(),
    exportOpen = false,
        settingsOpen = false,
    synthOpen = false,
    inputsOpen = false,
    help = false,
    onnew = () => {},
    onopen = () => {},
    onrecent = () => {},
    onsave = () => {},
    onsaveas = () => {},
    onexport = () => {},
        onsettings = () => {},
    onsynth = () => {},
    oninputs = () => {},
    onhelp = () => {},
  } = $props();

  let open = $state(false);
  let button = $state();
  let panel = $state();

  const items = () => [...(panel?.querySelectorAll('[role^="menuitem"]') ?? [])];
  function show(focusFirst = true) {
    open = true;
    if (focusFirst) queueMicrotask(() => items()[0]?.focus());
  }
  function close(refocus = true) {
    open = false;
    if (refocus) button?.focus();
  }
  function act(fn) {
    close();
    fn();
  }
    function keyOnButton(e) {
    if (e.key === 'ArrowDown') { e.preventDefault(); show(); }
    else if (e.key === 'Escape' && open) { e.preventDefault(); e.stopPropagation(); close(); }
  }
  function keyInMenu(e) {
    // Keys pressed in the menu are the menu's: Space/Enter pick an item, not play/stop; letters don't play pads.
    e.stopPropagation();const list = items();
    const i = list.indexOf(document.activeElement);
    const go = (k) => { e.preventDefault(); list[(k + list.length) % list.length]?.focus(); };
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); }
    else if (e.key === 'ArrowDown') go(i + 1);
    else if (e.key === 'ArrowUp') go(i - 1);
    else if (e.key === 'Home') go(0);
    else if (e.key === 'End') go(list.length - 1);
    else if (e.key === 'Tab') close(false);
  }
  $effect(() => {
    if (!open) return;
    const away = (e) => {
      if (!panel?.contains(e.target) && !button?.contains(e.target)) close(false);
    };
    document.addEventListener('pointerdown', away, true);
    return () => document.removeEventListener('pointerdown', away, true);
  });
</script>

<div class="menuwrap">
  <button bind:this={button} class="btn burger" aria-label="Menu" aria-haspopup="menu" aria-expanded={open} title="Menu"
    onclick={() => (open ? close() : show(false))} onkeydown={keyOnButton}>
    <span aria-hidden="true"><i></i><i></i><i></i></span>
  </button>
  {#if open}
    <!-- svelte-ignore a11y_interactive_supports_focus -->
    <div bind:this={panel} class="menu" role="menu" aria-label="Menu" onkeydown={keyInMenu}>
      {#if file}
        <div class="group" role="group" aria-label="Project">
          <button role="menuitem" onclick={() => act(onnew)}>New project<kbd>{shortcut('N')}</kbd></button>
          <button role="menuitem" onclick={() => act(onopen)}>Open…<kbd>{shortcut('O')}</kbd></button>
          {#if recent.length}
            <div class="sub" role="group" aria-label="Recent projects">
              <span class="lab">Recent</span>
              {#each recent as r}<button role="menuitem" class="recent" title={r.path} onclick={() => act(() => onrecent(r.path))}>{r.name}</button>{/each}
            </div>
          {/if}
          <button role="menuitem" onclick={() => act(onsave)}>Save<kbd>{shortcut('S')}</kbd></button>
          <button role="menuitem" onclick={() => act(onsaveas)}>Save as…<kbd>{shortcut('S', { shift: true })}</kbd></button>
          <button role="menuitemcheckbox" aria-checked={exportOpen} onclick={() => act(onexport)}>Export…<span class="tick">{exportOpen ? '✓' : ''}</span></button>
        </div>
                <hr />
        <div class="group" role="group" aria-label="Panels">
          <button role="menuitemcheckbox" aria-checked={synthOpen} onclick={() => act(onsynth)}>Synth<span class="tick">{synthOpen ? '✓' : ''}</span></button>
          <button role="menuitemcheckbox" aria-checked={inputsOpen} onclick={() => act(oninputs)}>Inputs<span class="tick">{inputsOpen ? '✓' : ''}</span></button>
        </div>
        <hr />
      {/if}
      <div class="group" role="group" aria-label="Colors">
        <span class="lab">Colors</span>
        <div class="swatches">
          {#each skins as [k, name, a, b]}
            <button role="menuitemradio" aria-checked={skin === k} aria-label="{name} theme" title={name} onclick={() => (skin = k)}><i style="--a:{a};--b:{b}"></i></button>
          {/each}
        </div>
      </div>
            <hr />
      {#if file}
        <button role="menuitemcheckbox" aria-checked={settingsOpen} onclick={() => act(onsettings)}>Settings<span class="tick">{settingsOpen ? '✓' : ''}</span></button>
      {/if}
      <button role="menuitemcheckbox" aria-checked={help} onclick={() => act(onhelp)}>Help<span class="tick">{help ? '✓' : ''}</span><kbd>?</kbd></button>
    </div>
  {/if}
</div>

<style>
  .menuwrap { position: relative; }
  .btn { border: 0; cursor: pointer; color: var(--ink); background: linear-gradient(var(--k1), var(--k2)); box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl); }
  .burger { width: 40px; height: 36px; border-radius: 10px; display: grid; place-items: center; padding: 0; }
  .burger[aria-expanded='true'] { background: var(--kon); color: var(--konk); }
  .burger span { display: grid; gap: 4px; }
  .burger i { display: block; width: 16px; height: 2px; border-radius: 1px; background: currentColor; }
  .menu {
    position: absolute; top: calc(100% + 8px); right: 0; z-index: 50; min-width: 240px; padding: 8px;
    display: grid; gap: 2px; border-radius: 14px; background: linear-gradient(180deg, var(--ch1), var(--ch2)); color: var(--ink);
    box-shadow: 0 12px 32px #0009, inset 0 1px 0 var(--hl); font-size: 14px;
  }
  .group { display: grid; gap: 2px; }
  .sub { display: grid; gap: 2px; padding-left: 10px; }
  .lab { font-size: 12px; color: var(--mut); padding: 6px 10px 2px; }
  [role^='menuitem'] {
    display: flex; align-items: center; gap: 12px; min-height: 34px; padding: 0 10px; border: 0; border-radius: 8px;
    background: none; color: inherit; font: inherit; text-align: left; cursor: pointer;
  }
  [role^='menuitem']:hover, [role^='menuitem']:focus-visible { background: var(--k1); outline: none; }
  .recent { color: var(--mut); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 260px; display: block; line-height: 34px; }
  kbd, .tick { margin-left: auto; font: 12px ui-monospace, monospace; color: var(--mut); }
  .tick + kbd { margin-left: 8px; }
  .tick { color: var(--acc); font-size: 14px; }
  hr { border: 0; border-top: 1px solid var(--trk); margin: 6px 4px; }
  .swatches { display: flex; gap: 8px; padding: 4px 10px 6px; }
  .swatches [role='menuitemradio'] { width: 30px; height: 30px; min-height: 0; padding: 0; border-radius: 50%; border: 2px solid transparent; }
  .swatches [aria-checked='true'] { border-color: var(--ink); }
  .swatches i { display: block; width: 100%; height: 100%; border-radius: 50%; background: linear-gradient(135deg, var(--a) 50%, var(--b) 50%); box-shadow: inset 0 0 0 1px #8888; }
</style>
