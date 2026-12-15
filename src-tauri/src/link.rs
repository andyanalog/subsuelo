//! Ableton Link: shared tempo, beat phase and start/stop with Ableton Live and other Link apps
//! on the same network.
//!
//! Built only with the `link` cargo feature (`npm run app:link`), because the Link library is
//! C++ and needs CMake to compile. Without it, the same API exists and reports "not available".
//!
//! The audio callback asks a [`Follower`] where Link is for each block and hands that to
//! `Engine::follow`, so the engine's own clock never drifts from the session.

use serde::Serialize;
use subsuelo_engine::SyncPoint;

/// Beats per bar used for phase: Subsuelo's patterns are one 4/4 bar long.
#[cfg(feature = "link")]
pub const QUANTUM: f64 = 4.0;

#[derive(Debug, Clone, Serialize)]
pub struct LinkInfo {
    /// This build includes Link.
    pub available: bool,
    pub enabled: bool,
    /// Other Link apps in the session.
    pub peers: u64,
    /// Share play/stop with peers (in Live: Preferences → Link → Start Stop Sync).
    pub start_stop: bool,
}

/// Called once per audio block with the engine frame at its start and the output latency in
/// nanoseconds. Returns where Link says the transport is, or `None` while Link is off.
pub type Follower = Box<dyn FnMut(u64, u64) -> Option<SyncPoint> + Send>;

#[cfg(feature = "link")]
mod imp {
    use super::{Follower, LinkInfo, QUANTUM};
    use rusty_link::{AblLink, HostTimeFilter, SessionState};
    use std::sync::{Arc, Mutex};
    use subsuelo_engine::SyncPoint;

    pub struct Link {
        link: Arc<AblLink>,
        /// Session state for the control threads (UI commands, MIDI). Not used by audio.
        app: Mutex<SessionState>,
    }

    impl Link {
        pub fn new(bpm: f64) -> Self {
            let link = AblLink::new(bpm);
            link.enable_start_stop_sync(true);
            Self {
                link: Arc::new(link),
                app: Mutex::new(SessionState::new()),
            }
        }

        pub fn info(&self) -> LinkInfo {
            LinkInfo {
                available: true,
                enabled: self.link.is_enabled(),
                peers: self.link.num_peers(),
                start_stop: self.link.is_start_stop_sync_enabled(),
            }
        }

        pub fn enabled(&self) -> bool {
            self.link.is_enabled()
        }

        pub fn set_enabled(&self, on: bool) {
            self.link.enable(on);
        }

        pub fn set_start_stop(&self, on: bool) {
            self.link.enable_start_stop_sync(on);
        }

        fn edit(&self, f: impl FnOnce(&mut SessionState, i64)) {
            let Ok(mut s) = self.app.lock() else { return };
            self.link.capture_app_session_state(&mut s);
            f(&mut s, self.link.clock_micros());
            self.link.commit_app_session_state(&s);
        }

        pub fn set_tempo(&self, bpm: f64) {
            self.edit(|s, now| s.set_tempo(bpm, now));
        }

        /// Start: right away when alone, otherwise on the session's next downbeat.
        pub fn play(&self) {
            self.edit(|s, now| s.set_is_playing_and_request_beat_at_time(true, now, 0.0, QUANTUM));
        }

        pub fn stop(&self) {
            self.edit(|s, now| s.set_is_playing(false, now));
        }

        /// Everything the audio callback needs, created here (not on the audio thread).
        pub fn follower(&self) -> Option<Follower> {
            let link = self.link.clone();
            let mut state = SessionState::new();
            let mut filter = HostTimeFilter::new();
            let mut was_playing = false;
            Some(Box::new(move |frame: u64, latency_nanos: u64| {
                // Real-time safe: no allocation, no locks (the filter's buffer is preallocated).
                let host = filter.sample_time_to_host_time(link.clock_micros(), frame);
                if !link.is_enabled() {
                    was_playing = false;
                    return None;
                }
                let heard_at = host + (latency_nanos / 1000) as i64;
                link.capture_audio_session_state(&mut state);
                let playing = state.is_playing();
                if playing && !was_playing {
                    // Our bar 1 starts where the session's play started, in phase with its bars.
                    state.request_beat_at_start_playing_time(0.0, QUANTUM);
                    link.commit_audio_session_state(&state);
                }
                was_playing = playing;
                Some(SyncPoint {
                    bpm: state.tempo(),
                    beat: state.beat_at_time(heard_at, QUANTUM),
                    playing,
                })
            }))
        }
    }
}

#[cfg(not(feature = "link"))]
mod imp {
    use super::{Follower, LinkInfo};

    /// Stand-in for builds without the `link` feature.
    pub struct Link;

    impl Link {
        pub fn new(_bpm: f64) -> Self {
            Self
        }
        pub fn info(&self) -> LinkInfo {
            LinkInfo {
                available: false,
                enabled: false,
                peers: 0,
                start_stop: false,
            }
        }
        pub fn enabled(&self) -> bool {
            false
        }
        pub fn set_enabled(&self, _on: bool) {}
        pub fn set_start_stop(&self, _on: bool) {}
        pub fn set_tempo(&self, _bpm: f64) {}
        pub fn play(&self) {}
        pub fn stop(&self) {}
        pub fn follower(&self) -> Option<Follower> {
            None
        }
    }
}

pub use imp::Link;

#[cfg(all(test, feature = "link"))]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Link instances in one process find each other: run these tests one at a time.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    /// A real Link instance, alone in its session: play starts at beat 0 and beats advance
    /// with time at the session tempo.
    #[test]
    fn alone_in_a_session_beats_follow_the_clock() {
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let link = Link::new(120.0);
        link.set_enabled(true);
        std::thread::sleep(std::time::Duration::from_millis(300));
        if link.info().peers > 0 {
            eprintln!(
                "skipped: another Link app is on this network (Live?), so this session isn't alone"
            );
            return;
        }
        let mut follow = link.follower().unwrap();
        // A fake sample clock that keeps pace with real time, like an audio device does.
        // (Counting a fixed 480 frames per sleep breaks on busy machines, where a 10 ms
        // sleep can take 30 ms: the clock falls behind and the tempo looks too fast.)
        let sr = 48_000.0f64;
        let start = std::time::Instant::now();
        let mut frame = 0u64;
        let mut tick = || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            frame = (start.elapsed().as_secs_f64() * sr) as u64;
            (follow(frame, 0), frame)
        };
        assert!(!tick().0.unwrap().playing);
        link.set_tempo(90.0);
        link.play();
        let (first, first_frame) = tick();
        let first = first.unwrap();
        assert!(first.playing);
        assert!((first.bpm - 90.0).abs() < 1e-6);
        for _ in 0..30 {
            tick();
        }
        let (later, later_frame) = tick();
        let later = later.unwrap();
        let secs = (later_frame - first_frame) as f64 / sr;
        let expected = (later.beat - first.beat) / secs * 60.0;
        assert!(
            first.beat > -0.1 && first.beat < 0.2,
            "starts near beat 0: {}",
            first.beat
        );
        assert!(
            (expected - 90.0).abs() < 15.0,
            "beats advance at ~90 BPM: {expected}"
        );
        link.stop();
        assert!(!tick().0.unwrap().playing);
        link.set_enabled(false);
        assert!(tick().0.is_none());
    }

    /// Two Link peers on this machine agree on tempo and bar phase. Needs a network that
    /// allows multicast on the loopback interface, so it is opt-in: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn two_peers_share_tempo_and_phase() {
        use std::time::{Duration, Instant};
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let a = Link::new(100.0);
        a.set_enabled(true);
        let b = Link::new(140.0);
        b.set_enabled(true);
        let t0 = Instant::now();
        while a.info().peers == 0 || b.info().peers == 0 {
            assert!(
                t0.elapsed() < Duration::from_secs(10),
                "peers never found each other"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        // Start/stop is shared from the moment of joining (Link keeps a joiner's own state),
        // so press play in the session now.
        a.stop();
        std::thread::sleep(Duration::from_millis(100));
        a.play();
        std::thread::sleep(Duration::from_millis(300));
        let (mut fa, mut fb) = (a.follower().unwrap(), b.follower().unwrap());
        let (mut sa, mut sb) = (None, None);
        for i in 1..=20u64 {
            sa = fa(i * 480, 0);
            sb = fb(i * 480, 0);
            std::thread::sleep(Duration::from_millis(10));
        }
        let (sa, sb) = (sa.unwrap(), sb.unwrap());
        // Two new sessions meeting at once: Link picks one tempo, and both peers use it.
        assert!(
            (sa.bpm - sb.bpm).abs() < 0.01,
            "one tempo: {} vs {}",
            sa.bpm,
            sb.bpm
        );
        assert!([100.0, 140.0].iter().any(|t| (sa.bpm - t).abs() < 0.01));
        assert!(sa.playing && sb.playing, "start/stop is shared");
        let phase = |b: f64| b.rem_euclid(QUANTUM);
        let d = (phase(sa.beat) - phase(sb.beat)).abs();
        assert!(
            !(0.05..=QUANTUM - 0.05).contains(&d),
            "same place in the bar: {} vs {}",
            sa.beat,
            sb.beat
        );
    }
}
