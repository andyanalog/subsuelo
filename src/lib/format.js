// Display formats shared by knobs.

/** The one-knob DJ filter (same mapping as the engine): "Off", "LP 2.1 kHz", "HP 150 Hz". */
export function filterFmt(v) {
  const hz = (f) => (f >= 1000 ? `${(f / 1000).toFixed(f >= 10000 ? 0 : 1)} kHz` : `${Math.round(f)} Hz`);
  if (v < 0.47) return `LP ${hz(60 * (20000 / 60) ** (v / 0.47))}`;
  if (v > 0.53) return `HP ${hz(20 * (9000 / 20) ** ((v - 0.53) / 0.47))}`;
  return 'Off';
}

/** EQ gain: "0 dB", "+3.0 dB", "Kill" at the bottom. */
export const dbFmt = (v) => (Math.abs(v) < 0.05 ? '0 dB' : v <= -23.9 ? 'Kill' : `${v > 0 ? '+' : ''}${(Math.round(v * 2) / 2).toFixed(1)} dB`);

/** Pan: "C" at the centre, "L50" / "R100" to the sides. */
export const panFmt = (v) => (Math.abs(v) < 0.005 ? 'C' : `${v < 0 ? 'L' : 'R'}${Math.round(Math.abs(v) * 100)}`);
