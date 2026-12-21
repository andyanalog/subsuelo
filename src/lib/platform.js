// Which computer this runs on, for the words the app shows (shortcuts, settings, drivers).
// Shortcuts themselves accept both ⌘ and Ctrl everywhere.
const ua = typeof navigator === 'undefined' ? '' : `${navigator.platform ?? ''} ${navigator.userAgent ?? ''}`;

export const isMac = /Mac/i.test(ua);
export const isWindows = /Win/i.test(ua);

/** A shortcut as this computer writes it: `shortcut('S')` → "⌘S" or "Ctrl+S". */
export const shortcut = (key, { shift = false } = {}) =>
  isMac ? `${shift ? '⇧' : ''}⌘${key}` : `Ctrl+${shift ? 'Shift+' : ''}${key}`;

/** The modifier in words, for sentences ("Cmd+Enter plays them"). */
export const modName = isMac ? 'Cmd' : 'Ctrl';

/** Where the microphone is allowed. */
export const micSettings = isWindows
  ? 'Settings → Privacy & security → Microphone (turn on “Let desktop apps access your microphone”)'
  : isMac
    ? 'System Settings → Privacy & Security → Microphone'
    : 'your system’s sound or privacy settings';
