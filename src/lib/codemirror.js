// CodeMirror 6 setup for Subsuelo code: highlighting, hit flashes, the step cursor in
// .steps("…") strings, and the session block at the top that the app rewrites.
import { EditorState, StateEffect, StateField, RangeSetBuilder, Transaction } from '@codemirror/state';
import { Decoration, EditorView, ViewPlugin, keymap, lineNumbers, drawSelection, highlightActiveLine } from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';

const PAD_ID = /[A-Da-d](?:1[0-6]|[1-9])(?![0-9A-Za-z])/y;
// Synth notes: c4, f#3, eb2, cs3, or a MIDI number (not after * where it's a repeat count).
const NOTE = /(?:[A-Ga-g][#sb]*-?\d?|\d{1,3})(?![0-9A-Za-z#])/y;
const SESSION = /^\s*(?:bpm\b|master\s*\.|[A-Da-d](?:1[0-6]|[1-9])\s*\.)/;
export const HEADER = '// session';

/** Where a // comment starts (outside quotes), or -1. */
export function commentAt(s) {
  let q = false;
  for (let i = 0; i < s.length - 1; i++) {
    if (s[i] === '"') q = !q;
    else if (!q && s[i] === '/' && s[i + 1] === '/') return i;
  }
  return -1;
}

/** The block's header: "// session" (any spacing, so "//session" too) or "// session · …". */
const HEADER_LINE = /^\/\/\s*session\s*(?:·.*)?$/i;

export const isSessionLine = (s) => {
  const t = s.trim();
  return HEADER_LINE.test(t) || (!t.startsWith('//') && SESSION.test(t));
};

/** Length of the session block at the top (statements, header, blank lines). Same rule as Rust. */
export function blockLen(text) {
  let n = 0;
  for (const line of text.split(/(?<=\n)/)) {
    if (!line.trim() || isSessionLine(line)) n += line.length;
    else break;
  }
  return n;
}

/** Pad index (0..63) for an id like "A1" / "d16". */
export function padIndex(id) {
  const b = 'ABCD'.indexOf(id[0].toUpperCase());
  return b * 16 + Number(id.slice(1)) - 1;
}

/** [from, to, class] spans for one line of text (positions relative to the line). */
export function lineTokens(text, ctx) {
  const out = [];
  const ci = commentAt(text);
  const code = ci < 0 ? text : text.slice(0, ci);
  const t = code.trim();
  if (ci >= 0) out.push([ci, text.length, text.trim() === HEADER ? 'cm-head' : 'cm-com']);
  if (!t) return out;
  const lead = code.length - code.trimStart().length;
  const padClass = (id) => `cm-pad cat-${ctx.category(padIndex(id)) || 'rec'}`;

  if (SESSION.test(code)) {
    const re = /("[^"]*")|(-?\d*\.?\d+)|(\.\s*[A-Za-z_]\w*)|(\bbpm\b|\bmaster\b)|([A-Da-d](?:1[0-6]|[1-9])(?![0-9]))/g;
    let m;
    let target = -1;
    while ((m = re.exec(code))) {
      const [from, to] = [m.index, m.index + m[0].length];
      if (m[1]) {
        out.push([from, to, 'cm-str']);
        // Step cursor: the current step of a .steps("…") string.
        const before = code.slice(0, from);
                // ctx.step counts 16ths over two bars (0..31); a one-bar string repeats every bar.
        const n = m[1].length - 2;
        const at = n > 16 ? ctx.step % 32 : ctx.step % 16;
        if (ctx.step >= 0 && /\.\s*steps\s*\(\s*$/.test(before) && target >= 0 && ctx.playing(target) && at < n) {
          out.push([from + 1 + at, from + 2 + at, `cm-now cat-${ctx.category(target) || 'rec'}`]);
        }
      } else if (m[2]) out.push([from, to, 'cm-num']);
      else if (m[3]) out.push([from, to, 'cm-fn']);
      else if (m[4]) out.push([from, to, 'cm-kw']);
      else if (m[5]) {
        target = padIndex(m[5]);
        out.push([from, to, padClass(m[5])]);
      }
    }
    return out;
  }

    let body = lead;
  let end = code.length;
  // `$: "…"`, `_$: "…"`, `$: synth "…"` or a bare `synth "…"`.
  const pre = /^\s*(?:(_?)\$:\s*)?(synth\b)?/.exec(code);
  const synth = !!pre[2];
  const prefixed = pre[0].includes('$:');
  if (prefixed || (synth && /^\s*"/.test(code.slice(pre[0].length)))) {
    if (pre[1]) {
      out.push([lead, code.length, 'cm-muted']);
      return out;
    }
    if (prefixed) out.push([lead, code.indexOf(':') + 1, 'cm-kw']);
    if (synth) out.push([pre.index + pre[0].length - 5, pre[0].length, 'cm-fn']);
    const q1 = code.indexOf('"', pre[0].length);
    const q2 = q1 < 0 ? -1 : code.indexOf('"', q1 + 1);
    if (q1 < 0) return out;
    out.push([q1, q1 + 1, 'cm-op']);
    if (q2 > 0) out.push([q2, q2 + 1, 'cm-op']);
    body = q1 + 1;
    end = q2 < 0 ? code.length : q2;
  }
    for (let i = body; i < end; ) {
    const re = synth ? NOTE : PAD_ID;
    re.lastIndex = i;
    const m = re.exec(code);
    if (m && m.index === i && m.index < end && !(synth && code[i - 1] === '*')) {
      out.push([i, i + m[0].length, synth ? 'cm-pad cat-mel' : padClass(m[0])]);
      i += m[0].length;
    } else if ('~[]<>,*?'.includes(code[i])) {
      out.push([i, i + 1, 'cm-op']);
      i++;
    } else if (/\d/.test(code[i])) {
      let j = i;
      while (j < end && /[\d.]/.test(code[j])) j++;
      out.push([i, j, 'cm-num']);
      i = j;
    } else i++;
  }
  return out;
}

const marks = new Map();
const mark = (cls) => {
  let d = marks.get(cls);
  if (!d) marks.set(cls, (d = Decoration.mark({ class: cls })));
  return d;
};

/** Ask the highlighter to redraw (pad colors, step cursor changed). */
export const refresh = StateEffect.define();

function highlighter(ctx) {
  const build = (view) => {
    const b = new RangeSetBuilder();
    for (const { from, to } of view.visibleRanges) {
      for (let pos = from; pos <= to; ) {
        const line = view.state.doc.lineAt(pos);
        const spans = lineTokens(line.text, ctx).sort((x, y) => x[0] - y[0] || x[1] - y[1]);
        let last = 0;
        for (const [a, z, c] of spans) {
          if (a < last) continue; // nested (step cursor inside a string): keep the outer one simple
          b.add(line.from + a, line.from + z, mark(c));
          last = z;
        }
        // Step cursors sit inside strings: add them after the string, as their own layer below.
        pos = line.to + 1;
      }
    }
    return b.finish();
  };
  const cursors = (view) => {
    const b = new RangeSetBuilder();
    for (const { from, to } of view.visibleRanges) {
      for (let pos = from; pos <= to; ) {
        const line = view.state.doc.lineAt(pos);
        for (const [a, z, c] of lineTokens(line.text, ctx)) if (c.startsWith('cm-now')) b.add(line.from + a, line.from + z, mark(c));
        pos = line.to + 1;
      }
    }
    return b.finish();
  };
  const plugin = (fn) =>
    ViewPlugin.fromClass(
      class {
        constructor(view) {
          this.decorations = fn(view);
        }
        update(u) {
          if (u.docChanged || u.viewportChanged || u.transactions.some((t) => t.effects.some((e) => e.is(refresh)))) this.decorations = fn(u.view);
        }
      },
      { decorations: (v) => v.decorations },
    );
  return [plugin(build), plugin(cursors)];
}

// Hit flashes: token ranges lit for a moment when they play.
const addHits = StateEffect.define();
const pruneHits = StateEffect.define();
const FLASH_MS = 130;
const hitField = StateField.define({
  create: () => ({ items: [], deco: Decoration.none }),
  update(v, tr) {
    let items = v.items;
    if (tr.docChanged) items = items.map((h) => ({ ...h, from: tr.changes.mapPos(h.from), to: tr.changes.mapPos(h.to) })).filter((h) => h.to > h.from);
    let changed = tr.docChanged;
    for (const e of tr.effects) {
      if (e.is(addHits)) {
        items = [...items.filter((h) => !e.value.some((n) => n.from === h.from)), ...e.value];
        changed = true;
      } else if (e.is(pruneHits)) {
        items = items.filter((h) => h.until > e.value);
        changed = true;
      }
    }
    if (!changed) return v;
    const sorted = [...items].sort((a, b) => a.from - b.from);
    const b = new RangeSetBuilder();
    for (const h of sorted) b.add(h.from, h.to, mark('cm-hit'));
    return { items, deco: b.finish() };
  },
  provide: (f) => EditorView.decorations.from(f, (v) => v.deco),
});

/** Light up the tokens with these engine keys ((line << 16) | column). */
export function flash(view, keys) {
  const doc = view.state.doc;
  const now = performance.now();
  const hits = [];
  for (const k of keys) {
    const ln = (k >>> 16) + 1;
    if (ln > doc.lines) continue;
    const line = doc.line(ln);
    const col = k & 0xffff;
    if (col >= line.length) continue;
        // Pad ids and synth notes (c4, eb3, 60) both light up whole.
    const re = /synth\s*"/.test(line.text.slice(0, col)) ? NOTE : PAD_ID;
    re.lastIndex = col;
    const m = re.exec(line.text);
    const len = m && m.index === col ? m[0].length : 1;
    hits.push({ from: line.from + col, to: line.from + col + len, until: now + FLASH_MS });
  }
  if (hits.length) view.dispatch({ effects: addHits.of(hits) });
  if (!view._pruneTimer) {
    view._pruneTimer = setInterval(() => {
      const items = view.state.field(hitField).items;
      if (!items.length) {
        clearInterval(view._pruneTimer);
        view._pruneTimer = 0;
        return;
      }
      view.dispatch({ effects: pruneHits.of(performance.now()) });
    }, 40);
  }
}

/** Replace the whole text (opening a project), outside the undo history. */
export function setText(view, text) {
  view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text }, annotations: Transaction.addToHistory.of(false) });
}

/**
 * The code with `block` as its only session block: at the top, and session lines anywhere
 * else removed (they'd be applied too and fight the pads). Comments, commented-out session
 * lines, patterns and the rest stay as written.
 */
export function withSessionBlock(text, block) {
  const top = blockLen(text);
  const kept = text
    .slice(top)
    .split(/(?<=\n)/)
    .filter((line) => !isSessionLine(line) || !line.trim());
  // Removing lines can leave runs of blank lines: keep at most one blank line in a row.
  const rest = kept.join('').replace(/\n{3,}/g, '\n\n').replace(/^\n+/, '');
  return block + (rest ? '\n\n' : '\n') + rest;
}

/** Put `block` in as the code's only session block, outside the undo history. Only the
 *  part that differs is replaced, so the cursor stays where it was. */
export function setSessionBlock(view, block) {
  const text = view.state.doc.toString();
  const next = withSessionBlock(text, block);
  if (next === text) return;
  let a = 0;
  while (a < text.length && a < next.length && text[a] === next[a]) a++;
  let b = 0;
  while (b < text.length - a && b < next.length - a && text[text.length - 1 - b] === next[next.length - 1 - b]) b++;
  view.dispatch({ changes: { from: a, to: text.length - b, insert: next.slice(a, next.length - b) }, annotations: Transaction.addToHistory.of(false) });
}

export function createEditor(parent, { doc, ctx, onchange, onrun, onhush }) {
  return new EditorView({
    parent,
    state: EditorState.create({
      doc,
      extensions: [
        lineNumbers(),
        history(),
        drawSelection(),
        EditorView.lineWrapping,
        highlightActiveLine(),
        EditorState.tabSize.of(2),
        keymap.of([
          { key: 'Mod-Enter', run: () => (onrun(), true) },
          { key: 'Mod-.', run: () => (onhush(), true) },
          { key: 'Escape', run: (v) => (v.contentDOM.blur(), true) },
          indentWithTab,
          ...historyKeymap,
          ...defaultKeymap,
        ]),
        highlighter(ctx),
        hitField,
        EditorView.updateListener.of((u) => u.docChanged && onchange(u.state.doc.toString())),
        EditorView.contentAttributes.of({ 'aria-label': 'Code', spellcheck: 'false', autocapitalize: 'off', autocorrect: 'off' }),
      ],
    }),
  });
}
