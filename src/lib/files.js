// File dialogs and drag-and-drop from Finder.
import { open, save, ask } from '@tauri-apps/plugin-dialog';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { inTauri } from './engine.js';

export const AUDIO = ['wav', 'aif', 'aiff', 'aifc', 'caf', 'flac', 'mp3', 'm4a', 'aac', 'mp4', 'ogg', 'oga'];
export const isAudio = (p) => AUDIO.includes(p.split('.').pop().toLowerCase());
export const isProject = (p) => /\.subsuelo\/?$/i.test(p);

/** Pick audio files (several allowed). Resolves to an array of paths. */
export async function pickAudio() {
  if (!inTauri) return [];
  const r = await open({ multiple: true, title: 'Load samples', filters: [{ name: 'Audio', extensions: AUDIO }] });
  return r == null ? [] : Array.isArray(r) ? r : [r];
}

/** Pick a .subsuelo project folder. */
export async function pickProject() {
  if (!inTauri) return null;
  return open({ directory: true, title: 'Open a Subsuelo project (.subsuelo folder)' });
}

/** Pick any folder. */
export async function pickFolder(title) {
  if (!inTauri) return null;
  return open({ directory: true, title });
}

/** Where to save a project. */
export async function pickSaveLocation(name) {
  if (!inTauri) return null;
  return save({ title: 'Save project', defaultPath: `${name || 'Untitled'}.subsuelo` });
}

export async function confirm(text, okLabel = 'Discard') {
  if (!inTauri) return true;
  return ask(text, { title: 'Subsuelo', kind: 'warning', okLabel, cancelLabel: 'Cancel' });
}

/**
 * Files dragged in from Finder. `handlers.over(x, y)` while dragging (CSS pixels, null when gone),
 * `handlers.drop(paths, x, y)` on drop.
 */
export function onFileDrop(handlers) {
    if (!inTauri) return () => {};
  let unlisten = () => {};
  let done = false;
  let webview;
  try {
    webview = getCurrentWebview();
  } catch (e) {
    console.warn('file drop unavailable', e);
    return () => {};
  }
  webview
    .onDragDropEvent((e) => {
      const p = e.payload;
      const r = window.devicePixelRatio || 1;
      if (p.type === 'enter' || p.type === 'over') handlers.over(p.position.x / r, p.position.y / r);
      else if (p.type === 'drop') {
        handlers.over(null);
        handlers.drop(p.paths, p.position.x / r, p.position.y / r);
      } else handlers.over(null);
    })
    .then((u) => (done ? u() : (unlisten = u)));
  return () => {
    done = true;
    unlisten();
  };
}
