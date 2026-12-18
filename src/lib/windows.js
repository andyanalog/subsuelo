// Detached windows: the Code, Pads and Synth panes can each open in their own window
// (code on a projector, pads on the laptop, the synth on a second screen). Every window runs this same app; ?pane=… says which part.
import { WebviewWindow, getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { inTauri } from './engine.js';

/** 'code' | 'pads' | 'synth' in a detached window, null in the main window. */
export const pane = new URLSearchParams(location.search).get('pane');

const SIZES = { code: [900, 760], pads: [1180, 900], synth: [1100, 720] };
const TITLES = { code: 'Subsuelo · Code', pads: 'Subsuelo · Pads', synth: 'Subsuelo · Synth' };

/** Open (or focus) a detached window. `onclosed` runs when it closes or fails to open. */
export async function detach(which, onclosed) {
  if (!inTauri) return false;
  const existing = await WebviewWindow.getByLabel(which);
  if (existing) {
    await existing.setFocus();
    return true;
  }
  const [width, height] = SIZES[which];
  const w = new WebviewWindow(which, { url: `index.html?pane=${which}`, title: TITLES[which], width, height, minWidth: 520, minHeight: 420 });
  w.once('tauri://error', (e) => onclosed(String(e.payload ?? 'could not open the window')));
  w.once('tauri://destroyed', () => onclosed());
  return true;
}

/** Close a detached window from the main window (dock it back). */
export async function close(which) {
  const w = inTauri ? await WebviewWindow.getByLabel(which) : null;
  await w?.close();
}

/** Close this detached window (its pane goes back to the main window). */
export function dockSelf() {
  if (inTauri) getCurrentWebviewWindow().close();
}
