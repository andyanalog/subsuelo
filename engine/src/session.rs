//! The session block at the top of the code: the whole kit state as text.
//!
//! ```text
//! // session
//! bpm(120)
//! master.filter(0.5).crush(0).delay(0.7).reverb(0.8).feedback(0.38).swing(0).volume(0.85)
//! A1.steps("x...x...x...x...")             16 steps = one bar, repeating
//! A1.steps("x...5...x..3x...x...x...x.x.x.xx")  32 steps = two bars; 1–9 = step velocity 10–90%
//! A1.pan(-0.5)
//! A13.reverb(0.5).mode("gate")
//! ```
//!
//! Turning a knob rewrites the block ([`generate`]); running the code applies it ([`apply`]).
//! A pad left out of the block goes back to its defaults. Same syntax as the web prototype.

use crate::command::PadMode;
use crate::pattern::{comment_start, is_session_line, pad_from_id, PatternError};
use crate::PADS;

pub const HEADER: &str = "// session";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadState {
    pub level: f32,
    pub pitch: f32,
    pub drive: f32,
    pub delay: f32,
    pub reverb: f32,
    /// DJ filter 0..1 (0.5 = off).
    pub filter: f32,
    /// EQ in dB (0 = flat).
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    /// Sidechain: hits duck everything else by this much (0 = off).
    pub duck: f32,
    /// Stereo position, -1..1.
    pub pan: f32,
    pub mode: PadMode,
    pub reverse: bool,
    pub muted: bool,
    /// Bit 0 = step 1.
    pub steps: crate::Steps,
}

impl Default for PadState {
    fn default() -> Self {
        Self {
            level: 0.9,
            pitch: 0.0,
            drive: 0.0,
            delay: 0.0,
            reverb: 0.0,
            filter: 0.5,
            low: 0.0,
            mid: 0.0,
            high: 0.0,
            duck: 0.0,
            pan: 0.0,
            mode: PadMode::OneShot,
            reverse: false,
            muted: false,
            steps: crate::Steps::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MasterState {
    pub filter: f32,
    pub crush: f32,
    pub delay: f32,
    pub reverb: f32,
    pub feedback: f32,
    pub volume: f32,
}

impl Default for MasterState {
    fn default() -> Self {
        Self {
            filter: 0.5,
            crush: 0.0,
            delay: 0.7,
            reverb: 0.8,
            feedback: 0.38,
            volume: 0.85,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub bpm: f32,
    pub swing: f32,
    pub master: MasterState,
    pub pads: Vec<PadState>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            bpm: 120.0,
            swing: 0.0,
            master: MasterState::default(),
            pads: vec![PadState::default(); PADS],
        }
    }
}

pub fn pad_id(pad: usize) -> String {
    format!("{}{}", ["A", "B", "C", "D"][pad / 16 % 4], pad % 16 + 1)
}

/// Two decimals, no trailing zeros: 0.38, 0.5, 1, 0.
fn num(v: f32) -> String {
    let r = (v as f64 * 100.0).round() / 100.0;
    if r == 0.0 {
        "0".into()
    } else {
        format!("{r}")
    }
}

/// "x" = a full hit, "1"–"9" = a hit at 10–90%, "." = rest; 16 or 32 characters.
fn steps_text(st: &crate::Steps) -> String {
    (0..st.len as usize)
        .map(|i| match st.on(i) {
            false => '.',
            true if st.vel[i] >= crate::Steps::FULL => 'x',
            true => char::from(b'0' + st.vel[i].max(1)),
        })
        .collect()
}

/// The session block for a state (no trailing newline).
pub fn generate(s: &Session) -> String {
    let m = &s.master;
    let mut out = vec![
        HEADER.to_string(),
        format!("bpm({})", (s.bpm as f64 * 10.0).round() / 10.0),
        format!(
            "master.filter({}).crush({}).delay({}).reverb({}).feedback({}).swing({}).volume({})",
            num(m.filter),
            num(m.crush),
            num(m.delay),
            num(m.reverb),
            num(m.feedback),
            num(s.swing),
            num(m.volume)
        ),
    ];
    let d = PadState::default();
    for (i, p) in s.pads.iter().enumerate() {
        let mut c = String::new();
        // A 32-step pad keeps its length even with no hits.
        if p.steps.bits != 0 || p.steps.len == 32 {
            c += &format!(".steps(\"{}\")", steps_text(&p.steps));
        }
        if (p.level - d.level).abs() > 0.004 {
            c += &format!(".level({})", num(p.level));
        }
        if p.pitch.round() != 0.0 {
            c += &format!(".pitch({})", p.pitch.round() as i32);
        }
        for (name, v) in [("drive", p.drive), ("delay", p.delay), ("reverb", p.reverb)] {
            if v > 0.004 {
                c += &format!(".{name}({})", num(v));
            }
        }
        if (p.filter - 0.5).abs() > 0.004 {
            c += &format!(".filter({})", num(p.filter));
        }
        for (name, v) in [("low", p.low), ("mid", p.mid), ("high", p.high)] {
            if v.abs() >= 0.05 {
                c += &format!(".{name}({})", num(v));
            }
        }
        if p.duck > 0.004 {
            c += &format!(".duck({})", num(p.duck));
        }
        if p.pan.abs() > 0.004 {
            c += &format!(".pan({})", num(p.pan));
        }
        if p.mode != PadMode::OneShot {
            c += &format!(".mode(\"{}\")", p.mode.name());
        }
        if p.reverse {
            c += ".rev()";
        }
        if p.muted {
            c += ".mute()";
        }
        if !c.is_empty() {
            out.push(pad_id(i) + &c);
        }
    }
    out.join("\n")
}

/// The block's header: "// session" with any spacing ("//session" too), or "// session · …".
fn is_header(s: &str) -> bool {
    match s.strip_prefix("//").map(str::trim_start) {
        Some(rest) => {
            let rest = rest.to_ascii_lowercase();
            rest.trim_end() == "session" || rest.starts_with("session ·")
        }
        None => false,
    }
}

/// Is this line part of the session block (a statement or the header)?
pub fn is_session(line: &str) -> bool {
    let s = line.trim();
    is_header(s) || (!s.starts_with("//") && is_session_line(s))
}

/// Are there session lines below the top block (a pasted or older block)? They'd be
/// applied too, so the editor folds them into the one block at the top.
pub fn has_stray_lines(text: &str) -> bool {
    text[block_len(text)..]
        .lines()
        .any(|l| !l.trim().is_empty() && is_session(l))
}

/// Byte length of the session block at the top of `text` (statements, header and blank lines),
/// so an editor can replace just that part.
pub fn block_len(text: &str) -> usize {
    let mut n = 0;
    for line in text.split_inclusive('\n') {
        if line.trim().is_empty() || is_session(line) {
            n += line.len();
        } else {
            break;
        }
    }
    n
}

enum Arg {
    None,
    Num(f32),
    Str(String),
}

struct Call {
    name: String,
    arg: Arg,
}

/// `target.fn(arg).fn(arg);`
fn parse_calls(mut rest: &str) -> Result<Vec<Call>, String> {
    let mut calls = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() || rest == ";" {
            return Ok(calls);
        }
        let Some(r) = rest.strip_prefix('.') else {
            return Err(format!(
                "can't read \"{}\"",
                rest.chars().take(14).collect::<String>()
            ));
        };
        let r = r.trim_start();
        let name_len = r
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(r.len());
        let name = &r[..name_len];
        let r = r[name_len..].trim_start();
        let Some(r) = r.strip_prefix('(') else {
            return Err(format!(".{name} needs ( )"));
        };
        let close = r
            .find(')')
            .ok_or_else(|| format!(".{name}( is missing )"))?;
        let inside = r[..close].trim();
        let arg = if inside.is_empty() {
            Arg::None
        } else if let Some(s) = inside.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            Arg::Str(s.to_string())
        } else {
            Arg::Num(
                inside
                    .parse::<f32>()
                    .map_err(|_| format!(".{name}() needs a number"))?,
            )
        };
        calls.push(Call {
            name: name.to_string(),
            arg,
        });
        rest = &r[close + 1..];
    }
}

fn number(c: &Call) -> Result<f32, String> {
    match c.arg {
        Arg::Num(v) if v.is_finite() => Ok(v),
        _ => Err(format!(".{}() needs a number", c.name)),
    }
}

fn apply_statement(s: &str, st: &mut Session) -> Result<(), String> {
    if let Some(rest) = s.strip_prefix("bpm") {
        let v = rest
            .trim()
            .trim_end_matches(';')
            .trim()
            .strip_prefix('(')
            .and_then(|r| r.strip_suffix(')'))
            .and_then(|r| r.trim().parse::<f32>().ok())
            .ok_or("write it as bpm(120)")?;
        st.bpm = ((v.clamp(20.0, 300.0) * 10.0).round()) / 10.0;
        return Ok(());
    }
    let dot = s.find('.').ok_or("expected a setting like A1.level(0.5)")?;
    let target = s[..dot].trim();
    let calls = parse_calls(&s[dot..])?;
    if target == "master" {
        for c in &calls {
            let v = number(c)?;
            let m = &mut st.master;
            match c.name.as_str() {
                "filter" => m.filter = v.clamp(0.0, 1.0),
                "crush" => m.crush = v.clamp(0.0, 1.0),
                "delay" => m.delay = v.clamp(0.0, 1.0),
                "reverb" => m.reverb = v.clamp(0.0, 1.0),
                "feedback" => m.feedback = v.clamp(0.0, 0.9),
                "swing" => st.swing = v.clamp(0.0, 1.0),
                "volume" => m.volume = v.clamp(0.0, 1.0),
                other => return Err(format!("master has no .{other}()")),
            }
        }
        return Ok(());
    }
    let pad = pad_from_id(target).ok_or_else(|| format!("no pad {target}"))? as usize;
    let p = &mut st.pads[pad];
    for c in &calls {
        match c.name.as_str() {
            "level" => p.level = number(c)?.clamp(0.0, 1.0),
            "pitch" => p.pitch = number(c)?.clamp(-12.0, 12.0).round(),
            "drive" => p.drive = number(c)?.clamp(0.0, 1.0),
            "delay" => p.delay = number(c)?.clamp(0.0, 1.0),
            "reverb" => p.reverb = number(c)?.clamp(0.0, 1.0),
            "filter" => p.filter = number(c)?.clamp(0.0, 1.0),
            "duck" => p.duck = number(c)?.clamp(0.0, 1.0),
            "pan" => p.pan = number(c)?.clamp(-1.0, 1.0),
            "low" => p.low = number(c)?.clamp(crate::tone::EQ_MIN_DB, crate::tone::EQ_MAX_DB),
            "mid" => p.mid = number(c)?.clamp(crate::tone::EQ_MIN_DB, crate::tone::EQ_MAX_DB),
            "high" => p.high = number(c)?.clamp(crate::tone::EQ_MIN_DB, crate::tone::EQ_MAX_DB),
            "steps" => {
                let Arg::Str(text) = &c.arg else {
                    return Err(".steps() needs a string like \"x...x...\"".into());
                };
                let n = text.chars().count();
                if n > crate::MAX_STEPS {
                    return Err(".steps() takes 16 steps (one bar) or 32 (two bars)".into());
                }
                let mut st = crate::Steps {
                    len: if n > 16 { 32 } else { 16 },
                    ..Default::default()
                };
                for (i, ch) in text.chars().enumerate() {
                    match ch {
                        'x' | 'X' | '*' => st.set(i, crate::Steps::FULL),
                        '1'..='9' => st.set(i, ch as u8 - b'0'),
                        '.' | '-' | '_' | '0' | ' ' => {}
                        _ => {
                            return Err(
                                "use x for a hit, 1–9 for a softer hit and . for a rest".into()
                            )
                        }
                    }
                }
                p.steps = st;
            }
            "mode" => {
                p.mode = match &c.arg {
                    Arg::Str(m) => PadMode::from_name(m),
                    _ => None,
                }
                .ok_or(".mode() is \"oneshot\", \"gate\" or \"loop\"")?;
            }
            "rev" => p.reverse = true,
            "mute" => p.muted = true,
            other => return Err(format!(".{other}() isn't a pad setting")),
        }
    }
    Ok(())
}

/// The state the code asks for. `Ok(None)` when it has no session lines (nothing to change).
/// When it has some, pads not mentioned go back to their defaults.
pub fn apply(text: &str, current: &Session) -> Result<Option<Session>, PatternError> {
    let mut st: Option<Session> = None;
    for (li, raw) in text.lines().enumerate() {
        let code = match comment_start(raw) {
            Some(c) => &raw[..c],
            None => raw,
        };
        let s = code.trim();
        if s.is_empty() || !is_session_line(s) {
            continue;
        }
        let st = st.get_or_insert_with(|| Session {
            pads: vec![PadState::default(); PADS],
            ..current.clone()
        });
        apply_statement(s, st).map_err(|message| PatternError {
            line: li + 1,
            message,
        })?;
    }
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Session {
        let mut s = Session {
            bpm: 97.5,
            swing: 0.25,
            ..Session::default()
        };
        s.master.filter = 0.3;
        s.pads[0].steps = crate::Steps::bar(0b0001_0001_0001_0001);
        s.pads[1].pitch = -3.0;
        s.pads[12] = PadState {
            reverb: 0.5,
            mode: PadMode::Gate,
            reverse: true,
            muted: true,
            ..PadState::default()
        };
        s.pads[63].level = 0.42;
        s
    }

    #[test]
    fn generates_the_prototype_format() {
        let text = generate(&sample());
        assert_eq!(
            text,
            "// session\nbpm(97.5)\nmaster.filter(0.3).crush(0).delay(0.7).reverb(0.8).feedback(0.38).swing(0.25).volume(0.85)\n\
             A1.steps(\"x...x...x...x...\")\nA2.pitch(-3)\nA13.reverb(0.5).mode(\"gate\").rev().mute()\nD16.level(0.42)"
        );
    }

    #[test]
    fn round_trips() {
        let s = sample();
        let text = generate(&s) + "\n\n$: \"A1*4\"\n";
        let back = apply(&text, &Session::default()).unwrap().unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn no_session_lines_changes_nothing() {
        assert_eq!(
            apply("$: \"A1 A2\"\n// just a comment", &sample()).unwrap(),
            None
        );
    }

    #[test]
    fn pads_left_out_return_to_defaults() {
        let st = apply("bpm(130)", &sample()).unwrap().unwrap();
        assert_eq!(st.bpm, 130.0);
        assert_eq!(st.pads[0], PadState::default());
        assert_eq!(st.master.filter, 0.3, "master untouched unless written");
    }

    #[test]
    fn errors_name_the_line() {
        let e = apply("bpm(120)\nA1.wobble(3)", &Session::default()).unwrap_err();
        assert_eq!(e.to_string(), "Line 2: .wobble() isn't a pad setting");
        let e = apply("A1.steps(\"x?\")", &Session::default()).unwrap_err();
        assert_eq!(
            e.message,
            "use x for a hit, 1–9 for a softer hit and . for a rest"
        );
        let e = apply("master.wah(1)", &Session::default()).unwrap_err();
        assert_eq!(e.message, "master has no .wah()");
        let e = apply("bpm 120", &Session::default()).unwrap_err();
        assert_eq!(e.message, "write it as bpm(120)");
    }

    #[test]
    fn comments_and_spacing_are_fine() {
        let st = apply(
            "  A1 . level( 0.5 ) . mute() ; // quiet\n",
            &Session::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(st.pads[0].level, 0.5);
        assert!(st.pads[0].muted);
    }

    #[test]
    fn block_length_covers_the_top_block_only() {
        let text = "// session\nbpm(120)\n\nA1.mute()\n// patterns\n$: \"A1\"\nA2.level(1)\n";
        assert_eq!(
            &text[..block_len(text)],
            "// session\nbpm(120)\n\nA1.mute()\n"
        );
    }

    #[test]
    fn pad_filter_and_eq_round_trip() {
        let mut s = Session::default();
        s.pads[5].filter = 0.25;
        s.pads[5].low = -6.5;
        s.pads[5].high = 3.0;
        s.pads[0].duck = 0.6;
        let text = generate(&s);
        assert!(text.contains("A6.filter(0.25).low(-6.5).high(3)"), "{text}");
        assert!(text.contains("A1.duck(0.6)"), "{text}");
        assert_eq!(apply(&text, &Session::default()).unwrap().unwrap(), s);
        // Out of range values are kept inside it.
        let t = "// session\nA1.low(-90).mid(40).filter(2)";
        let p = apply(t, &Session::default()).unwrap().unwrap().pads[0];
        assert_eq!((p.low, p.mid, p.filter), (-24.0, 12.0, 1.0));
    }

    #[test]
    fn headers_with_any_spacing_and_stray_blocks() {
        assert!(is_session("// session") && is_session("//session") && is_session("//   Session"));
        assert!(is_session("// session · 120 BPM"));
        assert!(!is_session("// sessions of the week") && !is_session("// A1.steps(\"x\")"));
        let one = "// session\nbpm(120)\nA1.level(0.5)\n\n// kick\n$: \"A1*4\"\n";
        assert!(!has_stray_lines(one));
        let two = "// session\nbpm(120)\n\n// kick\n$: \"A1*4\"\nA1.level(0.9)\n";
        assert!(has_stray_lines(two), "a live A1 line after the patterns");
        let under_comment = "// my set\n// session\nbpm(90)\n";
        assert!(
            has_stray_lines(under_comment),
            "block below a comment isn't the top block"
        );
        assert!(
            !has_stray_lines("// session\nbpm(1)\n\n//A1.level(0.2)\n"),
            "commented-out lines are fine"
        );
    }

    #[test]
    fn thirty_two_steps_velocities_and_pan_round_trip() {
        let mut s = Session::default();
        let mut st = crate::Steps {
            len: 32,
            ..Default::default()
        };
        st.set(0, 10);
        st.set(4, 5);
        st.set(11, 3);
        st.set(31, 10);
        s.pads[2].steps = st;
        s.pads[3].steps = crate::Steps {
            len: 32,
            ..Default::default()
        }; // two empty bars
        s.pads[4].pan = -0.5;
        let text = generate(&s);
        assert!(
            text.contains("A3.steps(\"x...5......3...................x\")"),
            "{text}"
        );
        assert!(
            text.contains("A4.steps(\"................................\")"),
            "length kept"
        );
        assert!(text.contains("A5.pan(-0.5)"), "{text}");
        assert_eq!(apply(&text, &Session::default()).unwrap().unwrap(), s);
        // 17–31 characters means two bars; 16 or fewer means one.
        let p = apply("A1.steps(\"x................x\")", &Session::default())
            .unwrap()
            .unwrap()
            .pads[0];
        assert_eq!((p.steps.len, p.steps.bits), (32, 1 | 1 << 17));
        let p = apply("A1.steps(\"x.5\")", &Session::default())
            .unwrap()
            .unwrap()
            .pads[0];
        assert_eq!((p.steps.len, p.steps.vel[2]), (16, 5));
        assert!(apply(
            &format!("A1.steps(\"{}\")", "x".repeat(33)),
            &Session::default()
        )
        .is_err());
        assert_eq!(
            apply("A1.pan(3)", &Session::default())
                .unwrap()
                .unwrap()
                .pads[0]
                .pan,
            1.0
        );
    }
}
