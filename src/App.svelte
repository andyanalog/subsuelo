<script>
  import { shortcut, modName } from './lib/platform.js';
  import { dbFmt, filterFmt, panFmt } from './lib/format.js';
  import { onMount } from 'svelte';
  import Knob from './lib/Knob.svelte';
  import Steps from './lib/Steps.svelte';
  import CodeEditor from './lib/CodeEditor.svelte';
      import MidiPanel from './lib/MidiPanel.svelte';
    import AudioPanel from './lib/AudioPanel.svelte';
    import Waveform from './lib/Waveform.svelte';
    import PerfPanel from './lib/PerfPanel.svelte';
    import ExportPanel from './lib/ExportPanel.svelte';
    import InputsPanel from './lib/InputsPanel.svelte';
    import SynthPanel from './lib/SynthPanel.svelte';
  import AppMenu from './lib/AppMenu.svelte';
  import * as files from './lib/files.js';
  import * as windows from './lib/windows.js';

  // In a detached window this app shows one pane only ('code', 'pads' or 'synth').
  const pane = windows.pane;
  const isMain = !pane;
  import * as engine from './lib/engine.js';

  const CODES = ['Digit1', 'Digit2', 'Digit3', 'Digit4', 'KeyQ', 'KeyW', 'KeyE', 'KeyR', 'KeyA', 'KeyS', 'KeyD', 'KeyF', 'KeyZ', 'KeyX', 'KeyC', 'KeyV'];
  const KEYS = '1234QWERASDFZXCV';
  const BANKS = ['A', 'B', 'C', 'D'];
  const MODES = [['oneshot', 'One shot'], ['gate', 'Gate'], ['loop', 'Loop']];
  const SLOTS = Array.from({ length: 16 }, (_, i) => i);
    const VIEWS = [['studio', 'Pads'], ['split', 'Both'], ['code', 'Code'], ['synth', 'Synth']];
  const SKINS = [['studio', 'Studio', '#1d1f23', '#ff6a4d'], ['mono', 'Black and white', '#000', '#fff'], ['blue', 'Blue and white', '#0b3a8c', '#fff'], ['term', 'Black and green', '#000', '#3ee07f'], ['paper', 'White and black', '#f2f1ec', '#121212'], ['yellow', 'Yellow and black', '#f7c41d', '#111']];
  const DEFAULT_CODE = `// patterns: each $: line loops one bar. ${modName}+Enter plays them.
// $: "A1*4"
// $: "~ A2 ~ A2"
// $: "[~ A5]*4"
// $: "[A9 ~ ~ A9] [~ ~ A10 ~] <A11 [A11 A11]> ~"
// $: synth "<[c3,eb3,g3] [ab2,c3,eb3]> ~ ~ ~"
`;

  const store = {
    get: (k, d) => { try { return localStorage.getItem('subsuelo.' + k) ?? d; } catch { return d; } },
    set: (k, v) => { try { localStorage.setItem('subsuelo.' + k, v); } catch {} },
  };

  let pads = $state(Array.from({ length: 64 }, (_, i) => ({
    id: BANKS[Math.floor(i / 16)] + ((i % 16) + 1), name: '', category: 'rec', mode: 'oneshot',
    level: 0.9, pitch: 0, drive: 0, delay: 0, reverb: 0, filter: 0.5, low: 0, mid: 0, high: 0, duck: 0, pan: 0, muted: false, reverse: false, steps: 0, step_len: 16, step_vel: [],
  })));
  let audio = $state(null);
  let memory = $state(0);
  let bank = $state(0);
  let sel = $state(0);
  let status = $state({ active: [0, 0], peak: 0, voices: 0, load: 0, xruns: 0, playing: false, position: 0 });
  let meter = $state(0);
  let master = $state({ filter: 0.5, crush: 0, delay: 0.7, reverb: 0.8, feedback: 0.38, volume: 0.85 });
  let bpm = $state(120);
  let swing = $state(0);
  let metronome = $state(false);
  let recordSteps = $state(false);
  let help = $state(false);
  let code = $state(store.get('code', DEFAULT_CODE));
  let codeMsg = $state('');
  let codeErr = $state(false);
    let editor = $state();
  let view = $state(store.get('view', 'studio'));
    let skin = $state(store.get('skin', 'studio'));
    let codeSize = $state(Number(store.get('codeSize', '15')));
  let visuals = $state(store.get('visuals', '1') === '1');
  const json = (k, d) => { try { return JSON.parse(store.get(k, '')) ?? d; } catch { return d; } };
  let midi = $state(json('midi', { input: null, output: null, send_notes: true, send_clock: false, follow_clock: false, offset_ms: 0 }));
  let mappings = $state(json('midiMap', []));
  let showMidi = $state(false);
  let learning = $state(false);
  let armed = $state(null);
  let midiActivity = $state(0);
      let midiError = $state('');

  // Project (a .subsuelo folder) and unsaved-change tracking.
  let project = $state({ path: null, name: 'Untitled' });
  let recent = $state(json('recent', []));
  let version = $state(0);
  let savedVersion = $state(0);
  let savedCode = $state(null);
  let notice = $state('');
  let noticeTimer = 0;
      let dropPad = $state(-1);
    let showPerf = $state(false);
    let stems = $state(null);
    let showExport = $state(false);
    let showInputs = $state(false);
  let synthPanel = $state();
  let synthEdited = 0; // when this window last changed the synth (don't reload over a knob drag)
  let synth = $state(null);
    const OFF_STRIP = { on: false, left: 0, right: 1, gain: 1, monitor: false, drive: 0, delay: 0, reverb: 0, out: 1, gate: 0, filter: 0.5, low: 0, mid: 0, high: 0, comp: 0, deess: 0, tune: 0, key: 0, scale: 0, harmony: 0, chord: 2, harmony_level: 0.7, vocoder: 0, carrier: 0 };
    let strips = $state(json('strips', [{ ...OFF_STRIP, on: true }, { ...OFF_STRIP }, { ...OFF_STRIP }, { ...OFF_STRIP }]).map((s) => ({ ...OFF_STRIP, ...s })));
  let recSource = $state(Number(store.get('recSource', '0')));
  let inChannels = $state(Number(store.get('inChannels', '2')));
  function saveInputs() {
    store.set('strips', JSON.stringify($state.snapshot(strips)));
    store.set('recSource', String(recSource));
    store.set('inChannels', String(inChannels));
  }
  let bankMb = $state([0, 0, 0, 0]);
  // Capture: armed kind, length while playing, and the capture in progress.
  let arm = $state(null);
  let capBars = $state(Number(store.get('capBars', '2')));
  let cap = $state(null);
  $effect(() => store.set('capBars', String(capBars)));
  const CAPS = [['rec', 'REC', 'Record from your audio input'], ['resample', 'RESAMPLE', 'Record the master output'], ['skip', 'SKIP BACK', 'Grab what just played'], ['overdub', 'OVERDUB', 'Record one pass over a playing loop pad (from your input)']];
  const dirty = $derived(version !== savedVersion || (savedCode !== null && code !== savedCode));
  function say(text, ms = 5000) {
    notice = text;
    clearTimeout(noticeTimer);
    if (ms) noticeTimer = setTimeout(() => (notice = ''), ms);
  }
  let link = $state({ available: false, enabled: false, peers: 0, start_stop: true });
  let linkNote = $state('');
    let bpmFocused = false;
  let bpmTouched = 0;

  const idx = $derived(bank * 16 + sel);
  const cur = $derived(pads[idx]);
  const pct = (v) => `${Math.round(v * 100)}%`;
  const fxText = $derived([['drive', cur.drive], ['delay', cur.delay], ['reverb', cur.reverb]].filter(([, v]) => v > 0.01).map(([n, v]) => `${n} ${pct(v)}`).join(', '));
  const position = $derived(status.playing ? `Bar ${Math.floor(status.position) + 1}.${Math.floor((status.position % 1) * 4) + 1}` : 'Stopped');
    // The 16th playing now, counted over two bars (0..31): 16-step pads use it modulo 16.
  const currentStep = $derived(status.playing ? Math.floor((((status.position % 2) + 2) % 2) * 16) : -1);

      $effect(() => store.set('code', code));
  let codeTimer = 0;
  $effect(() => {
    const text = code;
    if (!showCode) return;
    clearTimeout(codeTimer);
    codeTimer = setTimeout(() => windows.pane === 'code' && engine.sendCodeText(text), 250);
  });
    $effect(() => {
    document.documentElement.dataset.skin = skin;
    store.set('skin', skin);
    engine.sendUi({ skin }); // every window uses the same theme
  });
    $effect(() => store.set('codeSize', String(codeSize)));
  $effect(() => store.set('visuals', visuals ? '1' : '0'));
  $effect(() => store.set('view', view));
    const categories = $derived(pads.map((p) => p.category));

  // Panes moved to their own windows (main window only).
  let detached = $state({ code: false, pads: false, synth: false });
  const anyDetached = $derived(detached.code || detached.pads);
  // The layout the main window falls back to while the pads or the code are in their own window.
  const fallback = $derived(detached.pads ? 'code' : 'studio');
  // Is the synth the thing in front here? Then the laptop keys play it, not the pads.
  const synthHere = $derived(pane ? pane === 'synth' : view === 'synth' && !detached.synth);
  const showKit = $derived(pane ? pane === 'pads' : !detached.pads && (anyDetached || view !== 'code'));
  const showCode = $derived(pane ? pane === 'code' : !detached.code);
  const showTransport = $derived(pane !== 'code');
  const layout = $derived(
    pane ? ({ code: 'code', synth: 'synth' }[pane] ?? 'studio')
      : synthHere ? 'synth'
      : anyDetached ? fallback
      : view === 'synth' ? 'studio' : view,
  );
  const viewDisabled = (v) => (v === 'synth' ? detached.synth : anyDetached && v !== fallback);

  // Leaving the synth: let go of any notes the laptop keys still hold. Coming to it: fresh settings.
  $effect(() => {
    if (synthHere) refreshSynth();
    else synthPanel?.releaseAll();
  });
  async function refreshSynth() {
    if (performance.now() - synthEdited < 600) return;
    const s = await engine.session();
    if (s?.synth && performance.now() - synthEdited >= 600) synth = s.synth;
  }
  function openSynth() {
    if (detached.synth) detachPane('synth'); // already in its own window: bring it forward
    else view = 'synth';
  }

  async function detachPane(which) {
    if (which === 'code') engine.sendCodeText(code);
    const ok = await windows.detach(which, (err) => {
      detached[which] = false;
      if (which === 'code') code = store.get('code', code);
      if (err) codeMsg = `Could not open the window: ${err}`;
    });
    if (ok) detached[which] = true;
  }
  const dockPane = (which) => windows.close(which);

  // Keep the session block at the top of the code in step with the kit.
  let syncTimer = 0;
  function scheduleSync() {
    clearTimeout(syncTimer);
    syncTimer = setTimeout(syncCode, 100);
  }
    async function syncCode() {
    if (!showCode) return;
    const block = await engine.sessionCode(code).catch(() => null);
    if (block != null) editor?.setSession(block);
  }
  async function loadSession() {
    const s = await engine.session();
    if (!s) return;
                pads = s.pads.map((p) => ({ filter: 0.5, low: 0, mid: 0, high: 0, duck: 0, pan: 0, step_len: 16, step_vel: [], ...p }));
    audio = s.audio;
        memory = s.sample_memory_mb;
        if (s.bank_mb) bankMb = s.bank_mb;
    if (s.synth) synth = s.synth;
    bpm = s.bpm;
    swing = s.swing;
    metronome = s.metronome;
    if (s.master) master = s.master;
  }
    $effect(() => {
    const s = $state.snapshot(midi);
    if (!isMain) return; // MIDI settings live in the main window
    store.set('midi', JSON.stringify(s));
    midiError = '';
    engine.setMidiSettings(s);
  });
  $effect(() => {
    const m = $state.snapshot(mappings);
    if (!isMain) return;
    store.set('midiMap', JSON.stringify(m));
    engine.setMidiMappings(m);
  });
  $effect(() => {
    if (!learning && armed) { armed = null; engine.midiLearn(null); }
  });

      const PARAM_NAMES = { pitch: 'Pitch', level: 'Level', drive: 'Drive', delay: 'Delay', reverb: 'Reverb', filter: 'Filter', low: 'Low', mid: 'Mid', high: 'High', duck: 'Duck', pan: 'Pan', crush: 'Crush', feedback: 'Feedback', volume: 'Volume' };
  function describe(t) {
    if (t.kind === 'pad') return `${pads[t.pad]?.id} ${PARAM_NAMES[t.param] ?? t.param}`;
        if (t.kind === 'master') return `Master ${PARAM_NAMES[t.param] ?? t.param}`;
    if (t.kind === 'synth') return `Synth ${t.param.replace('f_', 'filter ').replace('_', ' ')}`;
    return t.kind === 'bpm' ? 'Tempo' : 'Swing';
  }
  /** Props that put a knob into MIDI learn for `target`. */
  function lk(target) {
    const m = mappings.find((x) => engine.sameTarget(x.target, target));
    return {
      learn: learning,
      armed: engine.sameTarget(armed, target),
      mapped: m ? `CC${m.cc}` : '',
      onlearn: () => { armed = target; engine.midiLearn(target); },
    };
  }
  function applyCc({ target, value }) {
    if (target.kind === 'pad') pads[target.pad][target.param] = value;
    else if (target.kind === 'master') master[target.param] = value;
    else if (target.kind === 'swing') swing = value;
        else if (target.kind === 'bpm') bpm = Math.round(value * 10) / 10;
    else if (target.kind === 'synth' && synth) synth[target.param] = value;
  }

  onMount(() => {
                    loadSession().then(async () => {
      syncCode();
      // Reopen the last project (main window only).
      const last = store.get('project', '');
      if (isMain && last) await openProject(last);
      else setTimeout(markSaved, 300);
      // Reopen the output the user chose last time (main window only).
                  if (isMain && store.get('stems', '0') === '1') stems = await engine.setStems(true).catch(() => null);
      if (isMain) {
        // Restore input strips; only open the input (mic dot) if one is monitored.
        const open = strips.some((s) => s.on && s.monitor);
        for (let i = 0; i < strips.length; i++) await engine.setInputStrip(i, $state.snapshot(strips[i]), open).catch(() => null);
        engine.setRecSource(recSource);
      }
      const want = json('audio', null);
      if (isMain && want && audio && !audio.error && (want.device !== audio.device || String(want.buffer ?? 'default') !== audio.buffer)) {
        const info = await engine.setAudio(want.device, want.buffer).catch(() => null);
        if (info) audio = info;
      }
    });
        engine.linkInfo().then(async (l) => {
      if (!l) return;
      link = l;
      if (isMain && l.available && store.get('link', '0') === '1') link = (await engine.setLink(true)) ?? link;
    });
    const offs = [
      engine.onStatus((s) => {
                status = s;
        meter = Math.max(s.peak, meter * 0.8);
        if (s.link) link = s.link;
        // Tempo can come from Link or MIDI clock: show what the engine actually runs at.
        if (s.bpm > 0 && !bpmFocused && performance.now() - bpmTouched > 400 && Math.abs(s.bpm - bpm) > 0.05) bpm = Math.round(s.bpm * 10) / 10;
      }),
            engine.onHits((keys) => editor?.flash(keys)),
            engine.onSessionChanged(scheduleSync),
      // The synth can be changed from another window (or MIDI): keep this one's knobs current.
      engine.onSessionChanged(() => synthHere && refreshSynth()),
            engine.onSessionReload(loadSession),
      engine.onUi((u) => {
        if (u?.skin && u.skin !== skin) skin = u.skin;
      }),
      engine.onCodeText((text) => {
        // Latest code from the window that has the editor; used when it docks back here.
        if (!showCode) code = text;
      }),
                        engine.onSteps(({ pad, steps, step_len, step_vel }) => Object.assign(pads[pad], { steps, step_len, step_vel })),
            engine.onSessionChanged((v) => (version = v)),
      engine.onCapture((c) => {
        if (c.phase === 'done' || c.phase === 'failed' || c.phase === 'idle') {
          cap = null;
          if (c.message) say(c.message, c.phase === 'failed' ? 9000 : 4000);
          if (c.phase === 'done') loadSession();
        } else if (cap) cap = { ...cap, phase: c.phase };
      }),
      files.onFileDrop({
        over: (x, y) => (dropPad = x == null ? -1 : padAt(x, y)),
        drop: (paths, x, y) => dropFiles(paths, padAt(x, y)),
      }),
      engine.onMidiCc(applyCc),
      engine.onMidiTempo((t) => (bpm = t)),
      engine.onMidiActivity(() => (midiActivity = performance.now())),
      engine.onMidiError((e) => { midiError = e; showMidi = true; }),
      engine.onMidiLearned((m) => {
        mappings = [...mappings.filter((x) => !(x.channel === m.channel && x.cc === m.cc) && !engine.sameTarget(x.target, m.target)), m];
        armed = null;
      }),
    ];
    return () => offs.forEach((off) => off());
  });

    // ---------- samples ----------
  function padAt(x, y) {
    const el = document.elementFromPoint(x, y)?.closest('[data-pad]');
    return el ? Number(el.dataset.pad) : -1;
  }
  async function loadInto(first, paths) {
    let pad = first;
    for (const path of paths) {
      if (pad >= 64) break;
      try {
        const r = await engine.loadSample(pad, path);
        if (r) {
          pads[pad] = r.pad;
          if (r.note) say(r.note);
        }
        pad++;
      } catch (e) {
        say(String(e));
      }
    }
    if (pad > first) say(`Loaded ${pad - first} sample${pad - first === 1 ? '' : 's'} from ${pads[first].id}`, 2500);
  }
  async function dropFiles(paths, target) {
    const proj = paths.find(files.isProject);
    if (proj && isMain) return openProject(proj);
    const audio = paths.filter(files.isAudio);
    if (!audio.length) return say('Drop audio files (WAV, AIFF, FLAC, MP3, M4A, Ogg) on a pad, or a .subsuelo project anywhere.');
    await loadInto(target >= 0 ? target : idx, audio);
  }
  async function pickSamples() {
    const paths = await files.pickAudio();
    if (paths.length) await loadInto(idx, paths);
  }
    async function cropSelected() {
    try {
      const before = pads[idx].seconds;
      const p = await engine.cropPad(idx);
      if (p) {
        pads[idx] = p;
                say(`Cropped ${p.id}: ${(p.seconds ?? 0).toFixed(2)} s${before ? ` (was ${before.toFixed(1)} s)` : ''}`, 3000);
        loadSession();
      }
    } catch (e) {
      say(String(e), 4000);
    }
  }
  async function clearSelected() {await engine.clearPad(idx);
    Object.assign(pads[idx], { name: '', category: 'rec', seconds: 0, start: 0, end: 1 });
  }
  function trim(s, e) {
    // Send in an order the engine accepts (start always stays before end).
    const p = pads[idx];
    const order = s < p.end ? [['start', s], ['end', e]] : [['end', e], ['start', s]];
    for (const [k, v] of order) engine.setPad(idx, k, v);
    p.start = s;
    p.end = e;
  }

  // ---------- projects ----------
  function remember(path, name) {
    store.set('project', path ?? '');
    if (!path) return;
    recent = [{ path, name }, ...recent.filter((r) => r.path !== path)].slice(0, 8);
    store.set('recent', JSON.stringify(recent));
  }
  function markSaved() {
    savedVersion = version;
    savedCode = code;
  }
  async function okToDiscard() {
    return !dirty || (await files.confirm(`${project.name} has unsaved changes. Discard them?`));
  }
  async function openProject(path) {
    if (!path || !(await okToDiscard())) return;
    try {
      say(`Opening ${path.split('/').pop()}…`, 0);
      const r = await engine.openProject(path);
      if (!r) return;
      project = { path: r.path, name: r.name };
      await loadSession();
      code = r.code ?? '';
      editor?.setText(code);
      await syncCode();
      remember(r.path, r.name);
      // Count the reload's own session change as saved.
      setTimeout(markSaved, 300);
      say(`Opened ${r.name}`, 2000);
    } catch (e) {
      say(String(e), 8000);
    }
  }
  async function saveProject(as = false) {
    let path = project.path;
    if (!path || as) {
      path = await files.pickSaveLocation(project.name);
      if (!path) return;
    }
    try {
      const r = await engine.saveProject(path, code);
      if (!r) return;
      project = { path: r.path, name: r.name };
      markSaved();
      remember(r.path, r.name);
      return true;
    } catch (e) {
      say(`Couldn't save: ${e}`, 8000);
    }
  }
  async function newProject() {
    if (!(await okToDiscard())) return;
    await engine.newProject();
    project = { path: null, name: 'Untitled' };
    await loadSession();
    code = DEFAULT_CODE;
    editor?.setText(code);
    await syncCode();
    remember(null);
    setTimeout(markSaved, 300);
  }
  // Autosave a saved project every 30 s when something changed.
  $effect(() => {
    if (!isMain) return;
    const t = setInterval(() => {
      if (project.path && dirty) saveProject();
    }, 30_000);
    return () => clearInterval(t);
  });

    // ---------- capture ----------
  function toggleArm(kind) {
    if (cap) {
      // A take that runs until stopped: any capture button stops it.
      if (cap.open) engine.captureStop();
      return;
    }
    arm = arm === kind ? null : kind;
    if (arm === 'skip') say(`Skip back: pick a pad for ${status.playing && capBars > 0 ? `the last ${capBars} bar${capBars > 1 ? 's' : ''}` : 'the last 10 seconds'}`, 0);
        else if (arm === 'overdub') say('Overdub: pick a playing loop pad', 0);
    else if (arm) say(`${arm === 'rec' ? 'REC' : 'RESAMPLE'} armed: pick a pad`, 0);
    else notice = '';
  }
  // Where a monitored voice's delay comes from (Inputs panel), in ms.
  const monitorDelay = $derived({
    input: status.input_ms ?? 0,
    output: status.latency_ms ?? 0,
    buffer: audio?.buffer && audio.buffer !== 'default' ? (Number(audio.buffer) / audio.sample_rate) * 1000 : 0,
    fx: status.fx_ms ?? [0, 0, 0, 0],
    device: audio?.device ?? '',
  });
    let inputApplied = false;
  async function capture(pad) {
    const kind = arm;
    arm = null;
    try {
      // First REC of the session: open the input chosen in Settings (macOS may ask for the mic).
            if ((kind === 'rec' || kind === 'overdub') && !inputApplied) {const pref = store.get('input', '');
        if (pref) await engine.setInput(pref);
        inputApplied = true;
      }
      const r = await engine.captureStart(kind, pad, capBars);
      if (!r) return;
            const open = kind !== 'skip' && kind !== 'overdub' && (!status.playing || capBars === 0);
      cap = { pad, kind, phase: r.phase, open };
            const what = kind === 'rec' ? 'REC' : kind === 'resample' ? 'RESAMPLE' : kind === 'overdub' ? 'OVERDUB' : 'SKIP BACK';
      if (kind === 'overdub') say(`OVERDUB: recording one pass into ${pads[pad].id} from its next loop start`, 0);
      else if (kind === 'skip') say(`${what} → ${pads[pad].id}…`, 0);
      else if (open && status.playing) say(`${what}: from the next downbeat into ${pads[pad].id}. Press it again to stop (it ends on a bar line).`, 0);
      else if (open) say(`${what}: recording into ${pads[pad].id}. Press it again to stop.`, 0);
      else say(`${what}: ${capBars} bar${capBars > 1 ? 's' : ''} from the next downbeat into ${pads[pad].id}, then it stops (choose Free to record until you press it again)`, 0);
    } catch (e) {
      say(String(e), 9000);
    }
  }
  async function cancelCapture() {
    cap = null;
    await engine.captureCancel();
    say('Capture cancelled', 2000);
  }

  function hit(i) {
    const padIdx = bank * 16 + i;
    if (cap && cap.pad === padIdx) {
      sel = i;
      if (cap.open) engine.captureStop();
      else cancelCapture();
      return;
    }
    if (arm) {
      sel = i;
      capture(padIdx);
      return;
    }
    sel = i;
    const p = pads[bank * 16 + i];
    if (!p.muted) engine.padDown(bank * 16 + i, recordSteps && status.playing);
  }
  const release = (i) => engine.padUp(bank * 16 + i);

  function toggleMute(i = sel) {
    const p = pads[bank * 16 + i];
    p.muted = !p.muted;
    engine.setPad(bank * 16 + i, 'mute', p.muted ? 1 : 0);
  }
  function toggleReverse() {
    cur.reverse = !cur.reverse;
    engine.setPad(idx, 'reverse', cur.reverse ? 1 : 0);
  }
  function setMode(m) {
    cur.mode = m;
    engine.setMode(idx, m);
  }
    function setSteps(bits, _label, extra = {}) {
    const p = pads[idx];
    p.steps = bits >>> 0;
    if (extra.len) p.step_len = extra.len;
    if (extra.vel) p.step_vel = extra.vel;
    engine.setSteps(idx, p.steps, extra.len, extra.vel);
  }
  function togglePlay() {
    if (status.playing) engine.stop();
    else engine.play();
  }
    async function toggleLink() {
    if (!link.available) {
      linkNote = linkNote ? '' : 'Ableton Link is not in this build. Install CMake (brew install cmake), then start the app with npm run app:link.';
      return;
    }
    link = (await engine.setLink(!link.enabled)) ?? link;
    store.set('link', link.enabled ? '1' : '0');
  }
  async function toggleLinkStartStop() {
    link = (await engine.setLinkStartStop(!link.start_stop)) ?? link;
  }
  function changeBpm(v) {
        bpm = Math.round(Math.min(220, Math.max(40, Number(v) || 120)) * 10) / 10;
    bpmTouched = performance.now();
    engine.setBpm(bpm);
  }
  async function run() {
    try {
      const r = await engine.runCode(code);
      if (!r) return;
      codeErr = false;
            codeMsg = (r.lines ? `Playing ${r.lines} pattern${r.lines === 1 ? '' : 's'}${r.bars > 1 ? ` · repeats every ${r.bars} bars` : ''}` : 'No active patterns') + (r.session_changed ? ' · session applied' : '');
      if (r.session_changed) await loadSession();
      if (!status.playing) engine.play();
    } catch (e) {
      codeErr = true;
      codeMsg = String(e);
    }
  }
  function hush() {
    engine.hush();
    codeErr = false;
    codeMsg = 'Patterns silenced. Steps keep playing.';
  }

  const held = new Set();
    function typing(e) {
    const t = e.target;
    return t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement || t instanceof HTMLSelectElement || !!t?.isContentEditable;
  }
  function keydown(e) {
        if (e.defaultPrevented) return; // handled by the editor
        if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') { e.preventDefault(); run(); return; }
    if (isMain && (e.metaKey || e.ctrlKey) && !e.altKey) {
      const k = e.key.toLowerCase();
      if (k === 's') { e.preventDefault(); saveProject(e.shiftKey); return; }
      if (k === 'o') { e.preventDefault(); files.pickProject().then(openProject); return; }
            if (k === 'n') { e.preventDefault(); newProject(); return; }
    }
    if ((e.metaKey || e.ctrlKey) && !e.altKey && !typing(e)) {
      const k = e.key.toLowerCase();
      if (k === 'z' || k === 'y') {
        e.preventDefault();
        const back = k === 'z' && !e.shiftKey;
        (back ? engine.undo() : engine.redo()).then(loadSession).catch((err) => say(String(err), 1500));
        return;
      }
    }
    if (typing(e) || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === ' ') { e.preventDefault(); document.activeElement?.blur?.(); togglePlay(); return; }
        if (e.key === 'Escape') {
      if (learning) learning = false;
      else if (arm) { arm = null; notice = ''; }
      else if (cap) cancelCapture();
      else engine.stopAll();
      return;
    }
    if (e.key === '?') { help = !help; return; }
    if (synthHere) {
      // The synth is in front: the laptop keys play it and never the pads.
      if (!e.shiftKey && synthPanel?.keyDown(e)) e.preventDefault();
      return;
    }
    const i = CODES.indexOf(e.code);
    if (i < 0) return;
    e.preventDefault();
    if (e.repeat) return;
    if (e.shiftKey) { toggleMute(i); return; }
    if (!held.has(i)) { held.add(i); hit(i); }
  }
  function keyup(e) {
    synthPanel?.keyUp(e);
    if (typing(e)) return;
    // Only pads this keyboard started (in the Synth view the keys never start pads).
    const i = CODES.indexOf(e.code);
    if (i >= 0 && held.has(i)) { held.delete(i); release(i); }
  }
</script>

<svelte:window onkeydown={keydown} onkeyup={keyup} onblur={() => synthPanel?.releaseAll()} />

<header class="top view-{layout}" class:help class:panehead={!!pane}>
        <div class="title">
    <div class="name">
      <h1>Subsuelo{#if pane}<span class="panename">{` · ${{ code: 'Code', pads: 'Pads', synth: 'Synth' }[pane] ?? pane}`}</span>{/if}</h1>
      {#if isMain}
        <span class="pname" title={project.path ?? 'Not saved yet'}>{project.name}{#if dirty}<i class="dirty" aria-label="unsaved changes">•</i>{/if}</span>
      {/if}
    </div>
  </div>
  <div class="chips mono">
    <button class="chip" class:on={showPerf} class:warn={(status.load_max ?? 0) >= 0.9} title="Audio engine load: click for the performance view" onclick={() => (showPerf = !showPerf)}>CPU {Math.round(status.load * 100)}%</button>
    <span title="Voices playing (max 64)">{status.voices} voices</span>
    <span class:warn={status.xruns > 0} title="Audio dropouts reported by the driver">{status.xruns} dropouts</span>
    {#if audio}<span class="hint" title="Output device">{audio.device} · {(audio.sample_rate / 1000).toFixed(1)} kHz · buffer {audio.buffer} · samples {memory.toFixed(1)} MB</span>{/if}
        {#if isMain}
      <div class="seg small" role="group" aria-label="View" title={anyDetached ? 'Some views are fixed while a pane is in its own window' : ''}>
        {#each VIEWS as [v, label]}<button class:on={layout === v} disabled={viewDisabled(v)} onclick={() => (view = v)}>{label}</button>{/each}
      </div>
      {#if engine.inTauri}
        <button class="btn small" class:on={detached.pads} onclick={() => (detached.pads ? dockPane('pads') : detachPane('pads'))} title="Open the pads in their own window">{detached.pads ? 'Dock pads' : 'Pads window'}</button>
        <button class="btn small" class:on={detached.code} onclick={() => (detached.code ? dockPane('code') : detachPane('code'))} title="Open the code in its own window (for a projector)">{detached.code ? 'Dock code' : 'Code window'}</button>
        <button class="btn small" class:on={detached.synth} onclick={() => (detached.synth ? dockPane('synth') : detachPane('synth'))} title="Open the synth in its own window (its laptop keys play the synth while it's in front)">{detached.synth ? 'Dock synth' : 'Synth window'}</button>
      {/if}
        {:else}
      {#if pane === 'code'}
        <div class="seg small" role="group" aria-label="Text size">
          <button aria-label="Smaller text" onclick={() => (codeSize = Math.max(11, codeSize - 2))}>A−</button>
          <button aria-label="Larger text" onclick={() => (codeSize = Math.min(40, codeSize + 2))}>A+</button>
        </div>
      {/if}
      <button class="btn small" onclick={windows.dockSelf} title="Close this window and show the {pane} in the main window">Dock</button>
    {/if}
    <div class="menuslot">
      <AppMenu file={isMain} {recent} skins={SKINS} bind:skin exportOpen={showExport} settingsOpen={showMidi}
      onnew={newProject} onopen={() => files.pickProject().then(openProject)} onrecent={openProject}
      onsave={() => saveProject()} onsaveas={() => saveProject(true)}
      onexport={() => (showExport = !showExport)} onsettings={() => (showMidi = !showMidi)}
      synthOpen={synthHere || detached.synth} inputsOpen={showInputs} {help}
      onsynth={openSynth} oninputs={() => (showInputs = !showInputs)} onhelp={() => (help = !help)} />
    </div>
  </div>
</header>

{#if !engine.inTauri}
  <p class="banner">This is the interface only. Run <code>npm run app</code> to start it with the audio engine.</p>
{:else if audio?.error}
  <p class="banner">Audio output could not start: {audio.error}</p>
{/if}

<main class="stage view-{layout}" class:help class:pane={!!pane}>
  {#if showTransport}
  <section class="transport unit">
    <button class="btn play" class:on={status.playing} onclick={togglePlay}>{status.playing ? 'Stop' : 'Play'}<span class="hint"> · Space</span></button>
    <b class="mono pos">{position}</b>
    <div class="bpm">
      <button class="btn" aria-label="Slower" onclick={() => changeBpm(bpm - 1)}>−</button>
      <input class="mono" type="number" min="40" max="220" step="0.1" value={bpm} aria-label="BPM" onfocus={() => (bpmFocused = true)} onblur={() => (bpmFocused = false)} onchange={(e) => changeBpm(e.currentTarget.value)} />
      <button class="btn" aria-label="Faster" onclick={() => changeBpm(bpm + 1)}>+</button>
      <span class="unit-label">BPM</span>
    </div>
        <button class="btn link" class:on={link.enabled} class:off={!link.available} onclick={toggleLink}
      title={link.available ? 'Sync tempo, bars and play/stop with Ableton Live and other Link apps' : 'Not in this build'}>
      Link{#if link.enabled}<span class="peers">{link.peers} {link.peers === 1 ? 'app' : 'apps'}</span>{/if}
    </button>
    {#if link.enabled}
      <button class="btn" class:on={link.start_stop} onclick={toggleLinkStartStop} title="Share play and stop with Link apps that have Start Stop Sync on">Sync play</button>
    {/if}
    <button class="btn" class:on={metronome} onclick={() => { metronome = !metronome; engine.setMetronome(metronome); }}>Click</button>
    <button class="btn rec" class:on={recordSteps} onclick={() => (recordSteps = !recordSteps)}>Record steps</button>
        <div class="swing"><Knob label="Swing" def={0} bind:value={swing} onchange={(v) => engine.setSwing(v)} {...lk({ kind: 'swing' })} /></div>
  </section>
  {/if}

    {#if linkNote}<p class="banner">{linkNote}</p>{/if}
    {#if notice}<p class="banner notice" role="status">{notice}</p>{/if}

  {#if synthHere && synth}
    <section class="unit synthunit"><SynthPanel bind:this={synthPanel} bind:synth {lk} onedit={() => (synthEdited = performance.now())} /></section>
  {/if}

  {#if showInputs && isMain}
    <section class="unit"><InputsPanel bind:strips bind:recSource bind:channels={inChannels} peaks={status.input_peaks ?? [0, 0, 0, 0]} reduction={status.input_reduction ?? [0, 0, 0, 0]} delay={monitorDelay} onchange={saveInputs} /></section>
  {/if}

  {#if showExport && isMain}
    <section class="unit"><ExportPanel {code} projectName={project.name} {bpm} onclose={() => (showExport = false)} /></section>
  {/if}

  {#if showPerf}
    <section class="unit"><PerfPanel {status} {audio} {memory} {bankMb} /></section>
  {/if}

  {#if isMain && (showMidi || learning)}
        <section class="unit settings">
            <AudioPanel bind:audio latencyMs={status.latency_ms ?? 0} onchosen={(c) => store.set('audio', JSON.stringify(c))}
                input={store.get('input', '')} oninput={(name) => { store.set('input', name); inputApplied = true; }}
        bind:stems onstems={(on) => store.set('stems', on ? '1' : '0')} />
      <hr />
      <MidiPanel bind:settings={midi} bind:learn={learning} {mappings} activity={midiActivity} error={midiError} {describe}
        onclear={(i) => (mappings = mappings.filter((_, j) => j !== i))} />
    </section>
  {/if}

    <div class="work" class:hidden={synthHere}>
    {#if showKit}
  <section class="unit grid2 kit">
    <div>
      <div class="screen mono">
        <div class="srow"><b class="pid">{cur.id}</b><span class="nm">{cur.name || 'Empty'}</span><span class="spos">{position}</span></div>
        <div class="srow info">{MODES.find((m) => m[0] === cur.mode)?.[1]}{cur.pitch ? ` · ${cur.pitch > 0 ? '+' : ''}${cur.pitch} st` : ''}{cur.reverse ? ' · reversed' : ''}{fxText ? ` · ${fxText}` : ''}{cur.muted ? ' · muted' : ''}</div>
                <Waveform pad={idx} info={cur} active={engine.isActive(status.active, idx)} onchange={trim} />
        <div class="meter"><i style="transform: scaleX({Math.min(1, meter)})"></i></div>
      </div>

      <div class="lab">Pad</div>
      <div class="row">
        <div class="seg">
          {#each MODES as [m, label]}<button class:on={cur.mode === m} onclick={() => setMode(m)}>{label}</button>{/each}
        </div>
        <button class="btn" class:on={cur.reverse} onclick={toggleReverse}>Reverse</button>
                <button class="btn" class:on={cur.muted} onclick={() => toggleMute()}>Mute</button>
        <button class="btn" onclick={pickSamples} title="Load audio files onto this pad (and the next ones)">Load…</button>
                {#if cur.name && (cur.start > 0 || cur.end < 1)}<button class="btn" onclick={cropSelected} title="Keep only the trimmed part (saves memory and disk; {shortcut('Z')} undoes)">Crop</button>{/if}
        {#if cur.name}<button class="btn" onclick={clearSelected} title="Empty this pad">Clear</button>{/if}
      </div>
      <div class="knobs">
        <Knob label="Pitch" min={-12} max={12} step={1} def={0} origin={0} bind:value={pads[idx].pitch} fmt={(v) => `${v > 0 ? '+' : ''}${v} st`} onchange={(v) => engine.setPad(idx, 'pitch', v)} {...lk({ kind: 'pad', pad: idx, param: 'pitch' })} />
                <Knob label="Level" def={0.9} bind:value={pads[idx].level} onchange={(v) => engine.setPad(idx, 'level', v)} {...lk({ kind: 'pad', pad: idx, param: 'level' })} />
        <Knob label="Pan" min={-1} max={1} def={0} origin={0} bind:value={pads[idx].pan} fmt={panFmt} onchange={(v) => engine.setPad(idx, 'pan', v)} {...lk({ kind: 'pad', pad: idx, param: 'pan' })} />
        <Knob label="Drive" def={0} color="var(--c-kick)" bind:value={pads[idx].drive} fmt={(v) => (v < 0.01 ? 'Off' : pct(v))} onchange={(v) => engine.setPad(idx, 'drive', v)} {...lk({ kind: 'pad', pad: idx, param: 'drive' })} />
        <Knob label="Delay" def={0} color="var(--c-hat)" bind:value={pads[idx].delay} onchange={(v) => engine.setPad(idx, 'delay', v)} {...lk({ kind: 'pad', pad: idx, param: 'delay' })} />
                <Knob label="Reverb" def={0} color="var(--c-mel)" bind:value={pads[idx].reverb} onchange={(v) => engine.setPad(idx, 'reverb', v)} {...lk({ kind: 'pad', pad: idx, param: 'reverb' })} />
      </div>
      <div class="knobs" role="group" aria-label="Filter, EQ and duck for this pad">
        <Knob label="Filter" def={0.5} origin={0.5} bind:value={pads[idx].filter} fmt={filterFmt} onchange={(v) => engine.setPad(idx, 'filter', v)} {...lk({ kind: 'pad', pad: idx, param: 'filter' })} />
        {#each [['low', 'Low'], ['mid', 'Mid'], ['high', 'High']] as [band, label]}
                    <Knob {label} min={-24} max={12} step={0.5} def={0} origin={0} color="var(--c-hat)" bind:value={pads[idx][band]} fmt={dbFmt} onchange={(v) => engine.setPad(idx, band, v)} {...lk({ kind: 'pad', pad: idx, param: band })} />
        {/each}
        <Knob label="Duck" def={0} color="var(--c-kick)" bind:value={pads[idx].duck} fmt={(v) => (v < 0.01 ? 'Off' : `−${Math.round(v * 100)}%`)} onchange={(v) => engine.setPad(idx, 'duck', v)} {...lk({ kind: 'pad', pad: idx, param: 'duck' })} />
      </div>

      <div class="lab">Master</div>
      <div class="knobs">
                <Knob label="Filter" def={0.5} origin={0.5} bind:value={master.filter} fmt={filterFmt} onchange={(v) => engine.setMaster('filter', v)} {...lk({ kind: 'master', param: 'filter' })} />
        <Knob label="Crush" def={0} bind:value={master.crush} fmt={(v) => (v < 0.02 ? 'Off' : `${Math.round(16 - v * 13)} bit`)} onchange={(v) => engine.setMaster('crush', v)} {...lk({ kind: 'master', param: 'crush' })} />
        <Knob label="Delay" def={0.7} color="var(--c-hat)" bind:value={master.delay} onchange={(v) => engine.setMaster('delay', v)} {...lk({ kind: 'master', param: 'delay' })} />
        <Knob label="Reverb" def={0.8} color="var(--c-mel)" bind:value={master.reverb} onchange={(v) => engine.setMaster('reverb', v)} {...lk({ kind: 'master', param: 'reverb' })} />
        <Knob label="Feedback" max={0.9} def={0.38} color="var(--c-hat)" bind:value={master.feedback} fmt={(v) => `${Math.round((v / 0.9) * 100)}%`} onchange={(v) => engine.setMaster('feedback', v)} {...lk({ kind: 'master', param: 'feedback' })} />
        <Knob label="Volume" def={0.85} bind:value={master.volume} onchange={(v) => engine.setMaster('volume', v)} {...lk({ kind: 'master', param: 'volume' })} />
      </div>
    </div>

    <div>
      <div class="banks">
        {#each BANKS as b, i}<button class="btn" class:on={bank === i} onclick={() => (bank = i)}>{b}</button>{/each}
                <button class="btn stop" onclick={() => engine.stopAll()}>Stop sounds</button>
      </div>
      <div class="caprow">
        {#each CAPS as [k, label, tip]}
          <button class="btn hot" class:on={arm === k} class:live={cap?.kind === k} title={tip} onclick={() => toggleArm(k)}>{label}</button>
        {/each}
        <div class="seg small" role="group" aria-label="Capture length in bars" title="How long REC and RESAMPLE record while the transport plays (stopped, they record until you press the pad again)">
          {#each [1, 2, 4, 8, 16, 32] as n}<button class:on={capBars === n} onclick={() => (capBars = n)}>{n}</button>{/each}
          <button class:on={capBars === 0} title="Record until you press the pad again (up to 2 minutes); while playing it starts on the downbeat and ends on a bar line" onclick={() => (capBars = 0)}>Free</button>
        </div>
        <span class="unit-label">{capBars === 0 ? 'until pressed' : 'bars'}</span>
        <span class="hint">Keys 1–4 · Q–R · A–F · Z–V · Shift mutes · Space plays · {shortcut('Z')} undo · Esc stops sounds · ? help</span>
      </div>
      <div class="pads">
        {#each SLOTS as i}
          {@const p = pads[bank * 16 + i]}
                              <button class="pad" data-pad={bank * 16 + i} class:armed={!!arm} class:capping={cap?.pad === bank * 16 + i} class:waiting={cap?.pad === bank * 16 + i && cap.phase === 'waiting'} class:drop={dropPad === bank * 16 + i} class:empty={!p.name} class:sel={sel === i} class:muted={p.muted} class:seq={p.steps !== 0}
            class:on={engine.isActive(status.active, bank * 16 + i)} style="--c: var(--c-{p.category})"
            onpointerdown={(e) => { e.preventDefault(); if (e.shiftKey) toggleMute(i); else { e.currentTarget.setPointerCapture(e.pointerId); hit(i); } }}
            onpointerup={() => release(i)} onpointercancel={() => release(i)}>
            <span class="pi">{p.id}</span>
            <span class="pn">{p.name ? p.name + (p.mode === 'loop' ? ' ↻' : '') : 'empty'}</span>
            <kbd class="hint">{KEYS[i]}</kbd>
            <i class="dot"></i>
          </button>
        {/each}
      </div>
            <div class="lab steps-lab">Steps for {cur.id}<span class="hint"> · drag to paint · Shift+click fills or clears all · 32 = two bars · Velocity: drag up and down</span></div>
      <Steps steps={cur.steps} len={cur.step_len} vel={cur.step_vel} current={currentStep} color="var(--c-{cur.category})" onchange={setSteps} />
    </div>
    </section>
  {/if}
    {#if showCode}
  <section class="unit codeunit">
        <CodeEditor bind:this={editor} bind:code message={codeMsg} error={codeErr} {categories} step={currentStep} size={pane === 'code' ? codeSize : 15} bind:visuals onrun={run} onhush={hush} />
  </section>
  {/if}
  {#if isMain && anyDetached}
    <p class="away mono">{[detached.pads && 'Pads', detached.code && 'Code'].filter(Boolean).join(' and ')} in {detached.pads && detached.code ? 'their own windows' : 'its own window'}.</p>
  {/if}
  </div>
</main>

<style>
  .top { max-width: 1240px; margin: 0 auto; padding: 18px 16px 12px; display: flex; flex-wrap: wrap; gap: 10px 20px; align-items: center; justify-content: space-between; }
  h1 { margin: 0; font-size: 40px; line-height: 1.05; letter-spacing: -0.02em; }
  .chips { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; justify-content: flex-end; flex: 1 1 auto; font-size: 13px; color: var(--mut); }
  .chips span { background: var(--well); padding: 6px 10px; border-radius: 8px; }
    .chips .warn { color: var(--acc); }
  .chip { border: 0; font: inherit; background: var(--well); color: var(--mut); padding: 6px 10px; border-radius: 8px; cursor: pointer; }
  .chip.on { background: var(--kon); color: var(--konk); }
  .banner { max-width: 1208px; margin: 0 auto 14px; padding: 12px 16px; border-radius: 12px; background: var(--well); color: var(--mut); }
  .banner code { color: var(--ink); }
  .stage { max-width: 1240px; margin: 0 auto; padding: 0 16px 24px; display: grid; gap: 18px; }
  :global(.hint) { display: none !important; }
  .help :global(.hint) { display: inline !important; }
  .unit { background: linear-gradient(180deg, var(--ch1), var(--ch2)); border-radius: 24px; padding: 22px; box-shadow: inset 0 1px 0 var(--hl), 0 30px 70px -34px #000c; }
  .transport { display: flex; flex-wrap: wrap; gap: 12px 16px; align-items: center; padding: 14px 22px; }
  .transport .play { min-width: 96px; }
  .pos { min-width: 92px; color: var(--ink); }
  .bpm { display: inline-flex; align-items: center; gap: 6px; }
  .bpm input { width: 74px; min-height: 44px; border: 0; border-radius: 10px; background: var(--well); color: var(--ink); font-size: 18px; font-weight: 600; text-align: center; box-shadow: inset 0 1px 3px #0006; }
  .unit-label { color: var(--mut); font-size: 13px; }
  .swing { margin-left: auto; }
    .btn.link .peers { margin-left: 8px; font-size: 12px; opacity: 0.75; font-variant-numeric: tabular-nums; }
  .btn.link.off { opacity: 0.55; }
  .stage .banner { margin: 0; }
  .btn.rec.on { background: var(--acc); color: var(--accink); }
    .work { display: grid; gap: 18px; }
  .work.hidden { display: none; }
    .stage.view-split, .top.view-split { max-width: 1680px; }
  .view-split .work { grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); align-items: start; }
  .view-split .grid2 { grid-template-columns: minmax(0, 1fr); }
  .view-split .codeunit { position: sticky; top: 12px; --code-h: calc(100vh - 220px); }
  .view-code .codeunit { --code-h: calc(100vh - 250px); }
  @media (max-width: 1100px) { .view-split .work { grid-template-columns: minmax(0, 1fr); } }
      .settings hr { border: 0; border-top: 1px solid var(--trk); margin: 20px 0; }
    .title { display: flex; align-items: center; gap: 16px; }
  .menuslot { margin-left: auto; }
  .name { display: flex; align-items: baseline; gap: 14px; flex-wrap: wrap; font-size: 13px; }
  .pname { color: var(--ink); font-weight: 600; margin-right: 4px; max-width: 260px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dirty { color: var(--acc); font-style: normal; margin-left: 4px; }
  .btn.tiny { min-height: 28px; padding: 0 9px; font-size: 12px; border-radius: 8px; }
    .caprow { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; margin-bottom: 12px; }
  .btn.hot { font-weight: 700; letter-spacing: 0.02em; font-size: 13px; min-height: 36px; }
  .btn.hot.on { background: var(--acc); color: var(--accink); }
  .btn.hot.live { background: var(--acc); color: var(--accink); animation: pulse 1s ease-in-out infinite; }
  .pad.armed { outline: 2px dashed var(--acc); outline-offset: 2px; }
  .pad.capping { outline: 3px solid var(--acc); outline-offset: 2px; }
  .pad.capping::before { content: 'REC'; position: absolute; right: 10px; top: 9px; font: 700 11px ui-monospace, monospace; color: var(--acc); }
  .pad.capping.waiting { animation: pulse 0.5s steps(2) infinite; }
  @keyframes pulse { 50% { opacity: 0.55; } }
  .pad.drop { outline: 3px dashed var(--acc); outline-offset: 2px; }
  .notice { border: 1px solid var(--trk); }
  .panename { color: var(--mut); font-weight: 400; }
  .panehead h1 { font-size: 28px; }
    .stage.pane.view-code .codeunit { --code-h: calc(100vh - 210px); --code-min: calc(100vh - 210px); }
  .seg.disabled { opacity: 0.45; }
  .away { margin: 0; color: var(--mut); font-size: 13px; text-align: center; }
  .seg.small button { min-height: 32px; padding: 0 10px; font-size: 13px; }
  .grid2 { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1.1fr); gap: 26px; }
  @media (max-width: 900px) { .grid2 { grid-template-columns: minmax(0, 1fr); } }
  .screen { background: linear-gradient(180deg, var(--scr1), var(--scr)); border: 1px solid var(--scrb); border-radius: 14px; padding: 14px 16px; color: var(--sink); font-size: 13px; box-shadow: inset 0 2px 10px #0009; }
  .srow { display: flex; gap: 14px; align-items: baseline; }
  .pid { font-size: 26px; font-weight: 600; }
  .nm { font-size: 16px; flex: 1; }
  .info { margin-top: 8px; min-height: 1.4em; }
  .meter { height: 4px; background: var(--trk); border-radius: 2px; overflow: hidden; margin-top: 12px; }
  .meter i { display: block; height: 100%; width: 100%; background: var(--sink); transform-origin: left; }
  .lab { font-size: 13px; color: var(--mut); margin: 18px 0 8px; }
  .steps-lab { margin-top: 20px; }
  .row { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; margin-bottom: 12px; }
  .knobs { display: flex; flex-wrap: wrap; gap: 12px 16px; }
  .btn { min-height: 44px; padding: 0 14px; border: 0; border-radius: 10px; cursor: pointer; font-weight: 500; background: linear-gradient(var(--k1), var(--k2)); box-shadow: 0 3px 0 var(--sh), inset 0 1px 0 var(--hl); }
  .btn:active { transform: translateY(2px); box-shadow: 0 1px 0 var(--sh); }
  .btn.on { background: var(--kon); color: var(--konk); }
  .btn.small { min-height: 36px; padding: 0 12px; font-size: 13px; }
  .btn.round { width: 36px; min-height: 36px; padding: 0; border-radius: 50%; font-weight: 700; }
  .seg { display: inline-flex; background: var(--well); border-radius: 12px; padding: 3px; gap: 3px; box-shadow: inset 0 1px 3px #0006; }
  .seg button { min-height: 40px; padding: 0 12px; border: 0; border-radius: 9px; background: transparent; color: var(--mut); cursor: pointer; white-space: nowrap; }
  .seg button.on { background: var(--k1); color: var(--ink); box-shadow: inset 0 1px 0 var(--hl); }
  .banks { display: flex; gap: 8px; align-items: center; margin-bottom: 12px; flex-wrap: wrap; }
  .banks .btn { width: 52px; padding: 0; }
  .banks .btn.stop { width: auto; padding: 0 14px; margin-left: auto; }
  .banks .hint { width: 100%; color: var(--mut); font-size: 13px; }
  .pads { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 14px; }
  .pad { aspect-ratio: 1; border: 0; border-radius: 14px; position: relative; cursor: pointer; text-align: left; padding: 10px; display: flex; flex-direction: column; justify-content: space-between; background: linear-gradient(180deg, var(--p1), var(--p2)); box-shadow: 0 5px 0 var(--sh), inset 0 1px 0 var(--hl), inset 0 0 0 1px #0003; touch-action: none; }
  .pad .pi { font-weight: 700; font-size: 15px; color: var(--c); }
  .pad .pn { font-size: 13px; color: var(--mut); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding-right: 12px; }
  .pad kbd { position: absolute; right: 10px; top: 9px; font: 13px ui-monospace, monospace; color: var(--mut); opacity: 0.6; }
  .pad .dot { position: absolute; right: 10px; bottom: 11px; width: 7px; height: 7px; border-radius: 50%; background: var(--c); opacity: 0; }
  .pad.seq .dot { opacity: 1; }
  .pad.empty { background: linear-gradient(180deg, var(--e1), var(--e2)); }
  .pad.empty .pi { color: var(--mut); opacity: 0.6; }
  .pad.sel { box-shadow: 0 5px 0 var(--sh), inset 0 0 0 2px var(--c), inset 0 1px 0 var(--hl); }
  .pad.on { background: var(--c); transform: translateY(3px); box-shadow: 0 2px 0 var(--sh), 0 0 22px -8px var(--c); }
  .pad.on .pi, .pad.on .pn { color: var(--onc); opacity: 1; }
  .pad.muted { opacity: 0.38; }
  .pad.muted::after { content: 'M'; position: absolute; right: 10px; bottom: 7px; font: 700 13px ui-monospace, monospace; color: var(--acc); }
  .pad.muted .dot { display: none; }
</style>
