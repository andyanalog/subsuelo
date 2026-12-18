//! The pattern language (same syntax as the web prototype), compiled on the control thread
//! into per-bar event tables the audio thread can play without allocating.
//!
//! ```text
//! $: "A1*4"                 four kicks per bar
//! $: "~ A2 ~ A2"            rests and hits
//! $: "[~ A5]*4"             a group repeated 4 times
//! $: "<A10 A11>"            alternate per bar
//! $: "A7?"                  50% chance
//! $: "[A1,A9]"              layers played together
//! _$: "..."                 muted line
//! $: synth "c3 e3 <g3 a3>"  synth notes (c4 = MIDI 60; sharps c#4, flats eb4; or numbers 0–127)
//! $: synth "[c4,e4,g4] ~"   a chord; each note lasts its slot
//! $: "A1 A1:0.4"            :velocity (0..1) for a hit, synth notes too ("c3:0.5")
//! ```
//! Bare lines without `$:` are accepted as patterns too. `//` starts a comment.
//! Session lines (`bpm(...)`, `master....`, `A1.steps(...)`) are skipped here.

/// What an event plays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sound {
    /// Pad 0..64.
    Pad(u8),
    /// A synth note (MIDI number) lasting `len` of a bar.
    Note { note: u8, len: f32 },
}

/// One hit inside a bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PatEvent {
    /// Position in the bar, 0..1.
    pub offset: f32,
    pub sound: Sound,
    /// Velocity, 0..1 (1 unless the token says `:0.4`).
    pub vel: f32,
    /// Probability 0..1 that the hit plays (from `?`).
    pub chance: f32,
    /// Where the token is in the source: `(line << 16) | column`, for highlighting.
    pub key: u32,
}

/// Compiled patterns: the events of each bar, repeating every `bars.len()` bars.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub bars: Vec<Vec<PatEvent>>,
    /// Number of active pattern lines.
    pub lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternError {
    /// 1-based line number.
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for PatternError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for PatternError {}

/// Longest repeat cycle we expand. Alternations that would need more bars are approximated.
pub const MAX_PERIOD: usize = 64;

#[derive(Debug, Clone)]
enum Kind {
    Pad { pad: u8, key: u32, vel: f32 },
    Note { note: u8, key: u32, vel: f32 },
    Rest,
    Stack(Vec<Vec<Node>>),
    Alt(Vec<Node>),
}

#[derive(Debug, Clone)]
struct Node {
    kind: Kind,
    rep: u32,
    chance: f32,
}

struct Token<'a> {
    text: &'a str,
    col: usize,
}

fn tokenize(s: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, ch) in s.char_indices() {
        let single = matches!(ch, '[' | ']' | '<' | '>' | ',');
        if ch.is_whitespace() || single {
            if let Some(st) = start.take() {
                out.push(Token {
                    text: &s[st..i],
                    col: st,
                });
            }
            if single {
                out.push(Token {
                    text: &s[i..i + 1],
                    col: i,
                });
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(st) = start {
        out.push(Token {
            text: &s[st..],
            col: st,
        });
    }
    out
}

/// Pad id like A1..D16 → 0..63.
pub fn pad_from_id(id: &str) -> Option<u8> {
    let mut chars = id.chars();
    let bank = match chars.next()?.to_ascii_uppercase() {
        'A' => 0,
        'B' => 1,
        'C' => 2,
        'D' => 3,
        _ => return None,
    };
    let num: u8 = chars.as_str().parse().ok()?;
    if (1..=16).contains(&num) && !chars.as_str().starts_with('0') {
        Some(bank * 16 + num - 1)
    } else {
        None
    }
}

/// Note name like c4, f#3, eb2 (c4 = 60), or a MIDI number 0–127. No octave means octave 3.
pub fn note_from_name(name: &str) -> Option<u8> {
    if let Ok(n) = name.parse::<u8>() {
        return (n <= 127).then_some(n);
    }
    let mut chars = name.chars();
    let base: i32 = match chars.next()?.to_ascii_lowercase() {
        'c' => 0,
        'd' => 2,
        'e' => 4,
        'f' => 5,
        'g' => 7,
        'a' => 9,
        'b' => 11,
        _ => return None,
    };
    let mut rest = chars.as_str();
    let mut acc = 0;
    while let Some(c) = rest.chars().next() {
        match c {
            '#' | 's' => acc += 1,
            'b' => acc -= 1,
            _ => break,
        }
        rest = &rest[1..];
    }
    let octave: i32 = if rest.is_empty() {
        3
    } else {
        rest.parse().ok()?
    };
    if !(-1..=9).contains(&octave) {
        return None;
    }
    let n = (octave + 1) * 12 + base + acc;
    (0..=127).contains(&n).then_some(n as u8)
}

/// Applies `*n` and `?` suffixes. Returns false if the text isn't only suffixes.
fn apply_suffixes(node: &mut Node, mut s: &str) -> bool {
    while !s.is_empty() {
        if let Some(rest) = s.strip_prefix('?') {
            node.chance *= 0.5;
            s = rest;
        } else if let Some(rest) = s.strip_prefix('*') {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            let Ok(n) = digits.parse::<u32>() else {
                return false;
            };
            node.rep = node.rep.saturating_mul(n.clamp(1, 64));
            s = &rest[digits.len()..];
        } else {
            return false;
        }
    }
    true
}

struct Parser<'a> {
    toks: Vec<Token<'a>>,
    i: usize,
    base: usize,
    line: u32,
    /// Synth line: tokens are notes, not pads.
    notes: bool,
}

impl Parser<'_> {
    fn seq(&mut self, end: Option<&str>) -> Result<Vec<Vec<Node>>, String> {
        let mut layers: Vec<Vec<Node>> = vec![Vec::new()];
        while self.i < self.toks.len() {
            let tok = &self.toks[self.i];
            let t = tok.text;
            if Some(t) == end {
                self.i += 1;
                return Ok(layers);
            }
            match t {
                "]" | ">" => return Err(format!("unexpected {t}")),
                "," => {
                    self.i += 1;
                    layers.push(Vec::new());
                    continue;
                }
                _ => {}
            }
            let current = layers.last_mut().expect("at least one layer");
            if t.starts_with('*') || t.starts_with('?') {
                let Some(last) = current.last_mut() else {
                    return Err(format!("{t} needs something before it"));
                };
                if !apply_suffixes(last, t) {
                    return Err(format!("bad modifier {t}"));
                }
                self.i += 1;
                continue;
            }
            let node = if t == "[" {
                self.i += 1;
                Node {
                    kind: Kind::Stack(self.seq(Some("]"))?),
                    rep: 1,
                    chance: 1.0,
                }
            } else if t == "<" {
                self.i += 1;
                let items = self.seq(Some(">"))?.into_iter().flatten().collect();
                Node {
                    kind: Kind::Alt(items),
                    rep: 1,
                    chance: 1.0,
                }
            } else {
                let col = (self.base + tok.col) as u32;
                let name_len = t.find(['*', '?', ':']).unwrap_or(t.len());
                let (name, rest) = t.split_at(name_len);
                // `:0.4` velocity, before any `*n` / `?`.
                let (vel, suffix) = match rest.strip_prefix(':') {
                    Some(v) => {
                        let n = v.find(['*', '?']).unwrap_or(v.len());
                        let vel = v[..n]
                            .parse::<f32>()
                            .ok()
                            .filter(|x| (0.0..=1.0).contains(x))
                            .ok_or_else(|| {
                                format!("velocity in \"{t}\" must be 0..1, like A1:0.5")
                            })?;
                        (vel, &v[n..])
                    }
                    None => (1.0, rest),
                };
                let key = (self.line << 16) | col.min(0xFFFF);
                let kind = if name == "~" {
                    if vel != 1.0 {
                        return Err(format!("a rest has no velocity: \"{t}\""));
                    }
                    Kind::Rest
                } else if self.notes {
                    let note = note_from_name(name)
                        .ok_or_else(|| format!("unknown note \"{t}\" (try c4, f#3, eb2)"))?;
                    Kind::Note { note, key, vel }
                } else {
                    let pad = pad_from_id(name).ok_or_else(|| format!("unknown \"{t}\""))?;
                    Kind::Pad { pad, key, vel }
                };
                let mut node = Node {
                    kind,
                    rep: 1,
                    chance: 1.0,
                };
                if !apply_suffixes(&mut node, suffix) {
                    return Err(format!("unknown \"{t}\""));
                }
                self.i += 1;
                node
            };
            layers.last_mut().expect("at least one layer").push(node);
        }
        match end {
            Some(e) => Err(format!("missing {e}")),
            None => Ok(layers),
        }
    }
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

fn lcm(a: usize, b: usize) -> usize {
    (a / gcd(a, b) * b).min(MAX_PERIOD * 64)
}

/// Bars after which this node repeats (a multiple of the true period).
fn period(node: &Node) -> usize {
    match &node.kind {
        Kind::Pad { .. } | Kind::Note { .. } | Kind::Rest => 1,
        Kind::Stack(layers) => layers.iter().flatten().map(period).fold(1, lcm),
        Kind::Alt(items) => items.len().max(1) * items.iter().map(period).fold(1, lcm),
    }
}

fn eval_seq(items: &[Node], cyc: usize, t: f32, d: f32, chance: f32, out: &mut Vec<PatEvent>) {
    let n = items.len() as f32;
    for (k, it) in items.iter().enumerate() {
        eval_node(it, cyc, t + k as f32 * d / n, d / n, chance, out);
    }
}

fn eval_node(node: &Node, cyc: usize, t: f32, d: f32, chance: f32, out: &mut Vec<PatEvent>) {
    let r = node.rep.max(1) as usize;
    let chance = chance * node.chance;
    for j in 0..r {
        let c = cyc * r + j;
        let (tt, dd) = (t + j as f32 * d / r as f32, d / r as f32);
        match &node.kind {
            Kind::Pad { pad, key, vel } => out.push(PatEvent {
                offset: tt,
                sound: Sound::Pad(*pad),
                vel: *vel,
                chance,
                key: *key,
            }),
            Kind::Note { note, key, vel } => out.push(PatEvent {
                offset: tt,
                sound: Sound::Note {
                    note: *note,
                    len: dd,
                },
                vel: *vel,
                chance,
                key: *key,
            }),
            Kind::Rest => {}
            Kind::Stack(layers) => {
                for l in layers {
                    eval_seq(l, c, tt, dd, chance, out);
                }
            }
            Kind::Alt(items) if !items.is_empty() => {
                let n = items.len();
                eval_node(&items[c % n], c / n, tt, dd, chance, out);
            }
            Kind::Alt(_) => {}
        }
    }
}

/// Where the `//` comment starts, ignoring `//` inside quotes.
pub(crate) fn comment_start(line: &str) -> Option<usize> {
    let b = line.as_bytes();
    let mut quoted = false;
    for i in 0..b.len().saturating_sub(1) {
        match b[i] {
            b'"' => quoted = !quoted,
            b'/' if !quoted && b[i + 1] == b'/' => return Some(i),
            _ => {}
        }
    }
    None
}

pub(crate) fn is_session_line(s: &str) -> bool {
    if s.starts_with("bpm") || s.starts_with("master") {
        return true;
    }
    // A1.steps(...) etc.
    match s.find('.') {
        Some(dot) => pad_from_id(s[..dot].trim()).is_some(),
        None => false,
    }
}

/// Compile a whole code document. Returns the first error with its line number.
pub fn compile(text: &str) -> Result<Program, PatternError> {
    let mut lines: Vec<Vec<Vec<Node>>> = Vec::new();
    for (li, raw) in text.lines().enumerate() {
        let code = match comment_start(raw) {
            Some(c) => &raw[..c],
            None => raw,
        };
        let trimmed = code.trim_start();
        if trimmed.trim().is_empty() || is_session_line(trimmed.trim()) {
            continue;
        }
        let err = |message: String| PatternError {
            line: li + 1,
            message,
        };
        let lead = code.len() - trimmed.len();
        // A bare `synth "..."` line is the same as `$: synth "..."`.
        let bare_synth = trimmed.starts_with("synth") && trimmed[5..].trim_start().starts_with('"');
        let mut notes = false;
        let (body, base) = if let Some(rest) = trimmed
            .strip_prefix("_$:")
            .or_else(|| trimmed.strip_prefix("$:"))
            .or(bare_synth.then_some(trimmed))
        {
            let muted = trimmed.starts_with('_');
            let prefix = code.len() - rest.len();
            let q1 = rest
                .find('"')
                .ok_or_else(|| err("write patterns as $: \"A1 ~ A2 ~\"".into()))?;
            let q2 = rest[q1 + 1..]
                .find('"')
                .ok_or_else(|| err("missing closing \"".into()))?
                + q1
                + 1;
            match rest[..q1].trim() {
                "" => {}
                "synth" => notes = true,
                other => {
                    return Err(err(format!(
                        "unknown instrument \"{other}\" (use synth, or just the pads)"
                    )))
                }
            }
            if muted {
                continue;
            }
            (&rest[q1 + 1..q2], prefix + q1 + 1)
        } else {
            (trimmed, lead)
        };
        let mut p = Parser {
            toks: tokenize(body),
            i: 0,
            base,
            line: li as u32,
            notes,
        };
        let layers = p.seq(None).map_err(err)?;
        lines.push(layers);
    }

    let period = lines
        .iter()
        .flatten()
        .flatten()
        .map(period)
        .fold(1, lcm)
        .clamp(1, MAX_PERIOD);
    let mut bars = Vec::with_capacity(period);
    for bar in 0..period {
        let mut ev = Vec::new();
        for layers in &lines {
            for l in layers {
                eval_seq(l, bar, 0.0, 1.0, 1.0, &mut ev);
            }
        }
        ev.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        bars.push(ev);
    }
    Ok(Program {
        bars,
        lines: lines.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar0(src: &str) -> Vec<(f32, u8)> {
        compile(src).unwrap().bars[0]
            .iter()
            .filter_map(|e| match e.sound {
                Sound::Pad(p) => Some((e.offset, p)),
                Sound::Note { .. } => None,
            })
            .collect()
    }

    /// (offset, note, len) of bar `bar`.
    fn notes(src: &str, bar: usize) -> Vec<(f32, u8, f32)> {
        let p = compile(src).unwrap();
        p.bars[bar % p.bars.len()]
            .iter()
            .filter_map(|e| match e.sound {
                Sound::Note { note, len } => Some((e.offset, note, len)),
                Sound::Pad(_) => None,
            })
            .collect()
    }

    #[test]
    fn note_names() {
        let n = |s| note_from_name(s);
        assert_eq!(
            (
                n("c4"),
                n("a4"),
                n("C4"),
                n("c#4"),
                n("cs4"),
                n("db4"),
                n("eb2")
            ),
            (
                Some(60),
                Some(69),
                Some(60),
                Some(61),
                Some(61),
                Some(61),
                Some(39)
            )
        );
        assert_eq!(
            (
                n("b3"),
                n("bb3"),
                n("c"),
                n("c-1"),
                n("g9"),
                n("60"),
                n("0")
            ),
            (
                Some(59),
                Some(58),
                Some(48),
                Some(0),
                Some(127),
                Some(60),
                Some(0)
            )
        );
        assert_eq!(
            (n("h4"), n("c10"), n("g#9"), n("128"), n("c4x")),
            (None, None, None, None, None)
        );
    }

    #[test]
    fn synth_lines_play_notes_with_their_slot_length() {
        assert_eq!(
            notes(r#"$: synth "c3 e3 ~ g3""#, 0),
            vec![(0.0, 48, 0.25), (0.25, 52, 0.25), (0.75, 55, 0.25)]
        );
        // Chords: all notes at once, each lasting the slot.
        assert_eq!(
            notes(r#"$: synth "[c4,e4,g4] ~""#, 0),
            vec![(0.0, 60, 0.5), (0.0, 64, 0.5), (0.0, 67, 0.5)]
        );
        // Alternation over bars, and bare `synth` lines.
        let src = r#"synth "c3 <e3 f3>""#;
        assert_eq!((notes(src, 0)[1].1, notes(src, 1)[1].1), (52, 53));
        // Repeats shorten the notes.
        assert_eq!(notes(r#"$: synth "c2*4""#, 0)[3], (0.75, 36, 0.25));
    }

    #[test]
    fn synth_lines_mix_with_pad_lines() {
        let src = "$: \"A1*2\"\n$: synth \"c3\"\n_$: synth \"d3\"";
        let p = compile(src).unwrap();
        assert_eq!(p.lines, 2, "the muted synth line is skipped");
        assert_eq!(bar0(src), vec![(0.0, 0), (0.5, 0)]);
        assert_eq!(notes(src, 0), vec![(0.0, 48, 1.0)]);
        // The highlight key points at the note token.
        let e = p.bars[0]
            .iter()
            .find(|e| matches!(e.sound, Sound::Note { .. }))
            .unwrap();
        assert_eq!(e.key, (1 << 16) | 10);
    }

    #[test]
    fn synth_errors_say_what_is_wrong() {
        let e = compile("$: synth \"c3 h3\"").unwrap_err();
        assert!(
            e.message.contains("unknown note") && e.message.contains("h3"),
            "{e}"
        );
        let e = compile("$: drums \"A1\"").unwrap_err();
        assert!(e.message.contains("unknown instrument"), "{e}");
        // Notes aren't pads ("e3" has no bank E); "c3" on a pad line is pad C3.
        assert!(compile("$: \"e3\"").is_err());
        assert_eq!(
            compile("$: \"c3\"").unwrap().bars[0][0].sound,
            Sound::Pad(34)
        );
    }

    #[test]
    fn pad_ids() {
        assert_eq!(pad_from_id("A1"), Some(0));
        assert_eq!(pad_from_id("a16"), Some(15));
        assert_eq!(pad_from_id("D16"), Some(63));
        assert_eq!(pad_from_id("A17"), None);
        assert_eq!(pad_from_id("A0"), None);
        assert_eq!(pad_from_id("E1"), None);
    }

    #[test]
    fn repeat_and_rests() {
        assert_eq!(
            bar0("$: \"A1*4\""),
            vec![(0.0, 0), (0.25, 0), (0.5, 0), (0.75, 0)]
        );
        assert_eq!(bar0("$: \"~ A2 ~ A2\""), vec![(0.25, 1), (0.75, 1)]);
        assert_eq!(bar0("[~ A5]*2"), vec![(0.25, 4), (0.75, 4)]);
    }

    #[test]
    fn layers_and_lines_combine() {
        assert_eq!(
            bar0("$: \"[A1,A9]\"\n$: \"~ A2\""),
            vec![(0.0, 0), (0.0, 8), (0.5, 1)]
        );
    }

    #[test]
    fn alternation_spans_bars() {
        let p = compile("$: \"<A10 A11>\"").unwrap();
        assert_eq!(p.bars.len(), 2);
        assert_eq!(p.bars[0][0].sound, Sound::Pad(9));
        assert_eq!(p.bars[1][0].sound, Sound::Pad(10));
    }

    #[test]
    fn maybe_sets_chance() {
        let p = compile("A7? A7").unwrap();
        assert_eq!(p.bars[0][0].chance, 0.5);
        assert_eq!(p.bars[0][1].chance, 1.0);
    }

    #[test]
    fn keys_point_at_the_token() {
        let src = "// title\n$: \"~ A2\"";
        let p = compile(src).unwrap();
        let k = p.bars[0][0].key;
        let (line, col) = ((k >> 16) as usize, (k & 0xFFFF) as usize);
        assert_eq!(&src.lines().nth(line).unwrap()[col..col + 2], "A2");
    }

    #[test]
    fn muted_comments_and_session_lines_are_skipped() {
        let p = compile("bpm(120)\nA1.steps(\"x...\")\nmaster.volume(0.8)\n_$: \"A3\"\n// $: \"A4\"\n$: \"A5\" // tail").unwrap();
        assert_eq!(p.lines, 1);
        assert_eq!(p.bars[0].len(), 1);
        assert_eq!(p.bars[0][0].sound, Sound::Pad(4));
    }

    #[test]
    fn errors_name_the_line() {
        assert_eq!(compile("\n$: \"A1 [A2\"").unwrap_err().line, 2);
        assert!(compile("X9").unwrap_err().message.contains("X9"));
        assert!(compile("$: \"A1").is_err());
        assert!(compile("*4").is_err());
    }

    #[test]
    fn empty_document_is_silence() {
        let p = compile("// nothing\n\n").unwrap();
        assert_eq!(p.lines, 0);
        assert!(p.bars[0].is_empty());
    }

    #[test]
    fn velocity_suffix_for_pads_and_notes() {
        let p = compile("$: \"A1 A1:0.4*2 [A2:0.25? A3]\"").unwrap();
        let v: Vec<f32> = p.bars[0].iter().map(|e| e.vel).collect();
        assert_eq!(v, vec![1.0, 0.4, 0.4, 0.25, 1.0]);
        assert_eq!(p.bars[0][3].chance, 0.5, "? still works after a velocity");
        let n = compile("$: synth \"c3:0.5 [e3,g3:0.2]\"").unwrap();
        assert_eq!(
            n.bars[0].iter().map(|e| e.vel).collect::<Vec<_>>(),
            vec![0.5, 1.0, 0.2]
        );
        for bad in ["$: \"A1:2\"", "$: \"A1:x\"", "$: \"~:0.5\"", "$: \"A1:\""] {
            assert!(compile(bad).is_err(), "{bad} should be an error");
        }
        assert!(compile("$: \"A1:-0.1\"")
            .unwrap_err()
            .message
            .contains("0..1"));
    }
}
