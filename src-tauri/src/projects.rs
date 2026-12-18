//! Projects: a folder `Name.subsuelo/` holding `project.json` (every pad setting, master,
//! tempo, the code) and `samples/<pad>.wav` (32-bit float, each at its own sample rate).
//!
//! Saving rewrites only samples that changed since the last save to that folder, and writes
//! every file under a temporary name first, so a crash mid-save never leaves a broken project.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use subsuelo_engine::sample::Sample;

use crate::samples;
use crate::{MasterInfo, PadInfo};

pub const FORMAT: u32 = 1;

/// Per pad: its sample, or `None` when empty.
pub type PadSamples = Vec<Option<Arc<Sample>>>;
pub const EXTENSION: &str = "subsuelo";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectFile {
    pub format: u32,
    pub app_version: String,
    pub bpm: f32,
    pub swing: f32,
    pub metronome: bool,
    pub master: MasterInfo,
    pub pads: Vec<PadInfo>,
    /// Per pad: path of its sample inside the project folder, or null when empty.
    pub samples: Vec<Option<String>>,
    pub code: String,
    /// The synth's sound (missing in projects from before the synth).
    #[serde(default)]
    pub synth: Option<crate::synth_cfg::SynthConfig>,
}

/// What a save needs, cloned out of the app state so no lock is held while writing files.
pub struct Snapshot {
    pub file: ProjectFile,
    pub samples: PadSamples,
}

/// Which sample (by identity) is already on disk for each pad of the last folder saved.
#[derive(Default)]
pub struct SavedState {
    dir: Option<PathBuf>,
    on_disk: HashMap<usize, usize>,
}

impl SavedState {
    /// After opening a project its samples are already on disk.
    pub fn opened(dir: &Path, loaded: &[Option<Arc<Sample>>]) -> Self {
        let on_disk = loaded
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().map(|s| (i, Arc::as_ptr(s) as usize)))
            .collect();
        Self {
            dir: Some(dir.to_path_buf()),
            on_disk,
        }
    }
}

/// `My set` → `My set.subsuelo`; keeps an existing `.subsuelo`.
pub fn with_extension(path: &Path) -> PathBuf {
    if path.extension().is_some_and(|e| e == EXTENSION) {
        path.to_path_buf()
    } else {
        let mut p = path.as_os_str().to_owned();
        p.push(".");
        p.push(EXTENSION);
        PathBuf::from(p)
    }
}

pub fn name_of(dir: &Path) -> String {
    dir.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "Untitled".into())
}

fn write_atomic(
    path: &Path,
    write: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let tmp = path.with_extension("tmp-saving");
    write(&tmp)?;
    fs::rename(&tmp, path).map_err(|e| format!("can't save {}: {e}", path.display()))
}

/// Write the project to `dir` (created if needed).
pub fn save(dir: &Path, snap: &Snapshot, saved: &mut SavedState) -> Result<(), String> {
    let sdir = dir.join("samples");
    fs::create_dir_all(&sdir).map_err(|e| format!("can't create {}: {e}", sdir.display()))?;
    if saved.dir.as_deref() != Some(dir) {
        *saved = SavedState {
            dir: Some(dir.to_path_buf()),
            on_disk: HashMap::new(),
        };
    }
    let mut file = snap.file.clone();
    file.samples = vec![None; snap.samples.len()];
    for (i, s) in snap.samples.iter().enumerate() {
        let rel = format!("samples/{}.wav", snap.file.pads[i].id);
        let path = dir.join(&rel);
        match s {
            Some(sample) => {
                let id = Arc::as_ptr(sample) as usize;
                if saved.on_disk.get(&i) != Some(&id) || !path.exists() {
                    write_atomic(&path, |tmp| samples::write_wav(tmp, sample))?;
                    saved.on_disk.insert(i, id);
                }
                file.samples[i] = Some(rel);
            }
            None => {
                // The pad was cleared: its old file is no longer part of the project.
                if path.exists() {
                    fs::remove_file(&path)
                        .map_err(|e| format!("can't remove {}: {e}", path.display()))?;
                }
                saved.on_disk.remove(&i);
            }
        }
    }
    let json = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    write_atomic(&dir.join("project.json"), |tmp| {
        fs::write(tmp, &json).map_err(|e| format!("can't write {}: {e}", tmp.display()))
    })
}

/// A sample path from a project file, only if it stays inside the project folder.
fn inside(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("the project points outside its folder ({rel})"));
    }
    Ok(dir.join(p))
}

/// Read `dir/project.json` and decode its samples.
pub fn load(dir: &Path) -> Result<(ProjectFile, PadSamples), String> {
    let json_path = dir.join("project.json");
    let text = fs::read_to_string(&json_path).map_err(|_| {
        format!(
            "{} isn't a Subsuelo project (no project.json)",
            name_of(dir)
        )
    })?;
    let file: ProjectFile =
        serde_json::from_str(&text).map_err(|e| format!("project.json is damaged: {e}"))?;
    if file.format > FORMAT {
        return Err(format!(
            "this project was saved by a newer Subsuelo ({})",
            file.app_version
        ));
    }
    if file.pads.len() != file.samples.len() || file.pads.len() != subsuelo_engine::PADS {
        return Err("project.json has the wrong number of pads".into());
    }
    let mut loaded = Vec::with_capacity(file.samples.len());
    for rel in &file.samples {
        loaded.push(match rel {
            Some(rel) => {
                let path = inside(dir, rel)?;
                let (s, _) = samples::decode(&path).map_err(|e| format!("{rel}: {e}"))?;
                Some(Arc::new(s))
            }
            None => None,
        });
    }
    Ok((file, loaded))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(i: usize) -> PadInfo {
        PadInfo {
            id: subsuelo_engine::session::pad_id(i),
            name: format!("pad {i}"),
            category: "rec".into(),
            mode: "oneshot".into(),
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
            muted: false,
            reverse: false,
            steps: 0,
            step_len: 16,
            step_vel: Vec::new(),
            pan: 0.0,
            start: 0.0,
            end: 1.0,
            seconds: 0.0,
        }
    }

    fn snapshot(samples: Vec<Option<Arc<Sample>>>) -> Snapshot {
        let pads: Vec<PadInfo> = (0..subsuelo_engine::PADS).map(pad).collect();
        let master = MasterInfo {
            filter: 0.5,
            crush: 0.0,
            delay: 0.7,
            reverb: 0.8,
            feedback: 0.38,
            volume: 0.85,
        };
        Snapshot {
            file: ProjectFile {
                format: FORMAT,
                app_version: "test".into(),
                bpm: 97.0,
                swing: 0.1,
                metronome: true,
                master,
                pads,
                samples: vec![],
                code: "$: \"A1*4\"".into(),
                synth: None,
            },
            samples,
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir()
            .join(format!("subsuelo-proj-{}-{name}", std::process::id()))
            .join("Set.subsuelo");
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn saves_and_opens() {
        let d = dir("roundtrip");
        let mut s = vec![None; subsuelo_engine::PADS];
        s[0] = Some(Arc::new(Sample::mono(
            "kick",
            48_000.0,
            vec![0.5, -0.25, 0.0],
        )));
        s[17] = Some(Arc::new(Sample::stereo(
            "loop",
            44_100.0,
            vec![0.1; 100],
            vec![0.2; 100],
        )));
        let mut snap = snapshot(s);
        snap.file.pads[17].start = 0.25;
        let mut saved = SavedState::default();
        save(&d, &snap, &mut saved).unwrap();
        let (file, loaded) = load(&d).unwrap();
        assert_eq!(file.bpm, 97.0);
        assert_eq!(file.code, "$: \"A1*4\"");
        assert_eq!(file.pads[17].start, 0.25);
        assert_eq!(file.samples[0].as_deref(), Some("samples/A1.wav"));
        let b2 = loaded[17].as_ref().unwrap();
        assert_eq!(
            (b2.sample_rate, b2.channel_count(), b2.len()),
            (44_100.0, 2, 100)
        );
        assert_eq!(loaded[0].as_ref().unwrap().channel(0), &[0.5, -0.25, 0.0]);
        assert!(loaded[1].is_none());
        assert!(!d.join("project.json.tmp-saving").exists());
    }

    #[test]
    fn only_changed_samples_are_rewritten_and_cleared_pads_lose_their_file() {
        let d = dir("incremental");
        let kick = Arc::new(Sample::mono("kick", 48_000.0, vec![0.5; 10]));
        let mut s = vec![None; subsuelo_engine::PADS];
        s[0] = Some(kick.clone());
        s[1] = Some(Arc::new(Sample::mono("snare", 48_000.0, vec![0.3; 10])));
        let mut saved = SavedState::default();
        save(&d, &snapshot(s.clone()), &mut saved).unwrap();
        let a1 = d.join("samples/A1.wav");
        let before = fs::metadata(&a1).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        s[1] = None;
        save(&d, &snapshot(s), &mut saved).unwrap();
        assert_eq!(
            fs::metadata(&a1).unwrap().modified().unwrap(),
            before,
            "unchanged sample not rewritten"
        );
        assert!(
            !d.join("samples/A2.wav").exists(),
            "cleared pad's file removed"
        );
    }

    #[test]
    fn refuses_paths_outside_the_project() {
        let d = dir("escape");
        save(
            &d,
            &snapshot(vec![None; subsuelo_engine::PADS]),
            &mut SavedState::default(),
        )
        .unwrap();
        let text = fs::read_to_string(d.join("project.json")).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
        v["samples"][0] = serde_json::json!("../../secret.wav");
        fs::write(d.join("project.json"), v.to_string()).unwrap();
        let e = load(&d).unwrap_err();
        assert!(e.contains("outside its folder"), "{e}");
    }

    #[test]
    fn names_and_extension() {
        assert_eq!(
            with_extension(Path::new("/m/My set")),
            PathBuf::from("/m/My set.subsuelo")
        );
        assert_eq!(
            with_extension(Path::new("/m/My set.subsuelo")),
            PathBuf::from("/m/My set.subsuelo")
        );
        assert_eq!(name_of(Path::new("/m/My set.subsuelo")), "My set");
    }
}
