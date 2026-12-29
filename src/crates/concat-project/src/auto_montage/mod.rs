// SPDX-License-Identifier: AGPL-3.0-or-later

//! Automatic music montage planning.

use std::collections::BTreeMap;

use crate::model::{Clip, Transition};

/// A source video selected for the montage.
#[derive(Clone, Debug)]
pub struct Source {
    pub media_id: String,
    pub duration: f64,
}

/// Settings for an automatic montage.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Music beat positions in seconds.
    pub beats: Vec<f64>,
    pub music_duration: f64,
    pub clip_duration: f64,
    pub transition_duration: f64,
    pub track_id: String,
    pub transition_ids: Vec<String>,
}

/// Creates a first-pass montage from the supplied source videos.
///
/// The caller is responsible for selecting suitable moments and analysing
/// the music. This function places clips and distributes available transitions.
pub fn build_montage(
    sources: &[Source],
    settings: &Settings,
) -> Vec<Clip> {
    if sources.is_empty()
        || settings.music_duration <= 0.0
        || settings.clip_duration <= 0.0
    {
        return Vec::new();
    }

    let sources: Vec<&Source> = sources.iter().filter(|s| s.duration.is_finite() && s.duration > 0.0).collect();
    if sources.is_empty() || !settings.music_duration.is_finite() || !settings.clip_duration.is_finite() {
        return Vec::new();
    }
    let mut clips = Vec::new();
    let mut timeline_position = 0.0;
    let mut index = 0usize;

    while timeline_position < settings.music_duration {
        let source = sources[index % sources.len()];

        let mut duration = settings
            .clip_duration
            .min(source.duration)
            .min(settings.music_duration - timeline_position);

        let proposed_end = timeline_position + duration;
        let beat_end = snap_to_beat(proposed_end, &settings.beats, 0.2);
        if beat_end > timeline_position
            && beat_end <= timeline_position + source.duration
            && beat_end <= settings.music_duration {
            duration = beat_end - timeline_position;
        }
        if duration <= 0.0 {
            break;
        }

        let mut clip = Clip {
            id: format!("auto-{index}"),
            media_id: source.media_id.clone(),
            name: format!("Auto Montage {}", index + 1),
            track_id: settings.track_id.clone(),
            start: timeline_position,
            duration,
            source_start: 0.0,
            ..Default::default()
        };

        if !clips.is_empty() && !settings.transition_ids.is_empty() {
            let id = &settings.transition_ids[(index - 1) % settings.transition_ids.len()];
            let mut params = BTreeMap::new();

            if id == "capcraft.camera-shake" {
                params.insert("strength".to_string(), 45.0);
            }

            clip.transition_in = Some(Transition {
                id: id.clone(),
                duration: settings.transition_duration.min(duration),
                params,
            });
        }

        timeline_position += duration;
        clips.push(clip);
        index += 1;
    }

    clips
}


/// Creates the music clip for the complete montage.
pub fn build_music_clip(
    media_id: &str,
    track_id: &str,
    duration: f64,
) -> Clip {
    Clip {
        id: "auto-music".into(),
        media_id: media_id.into(),
        name: "Music".into(),
        track_id: track_id.into(),
        kind: crate::model::ClipKind::Audio,
        start: 0.0,
        duration,
        volume: 1.0,
        ..Default::default()
    }
}

/// Registers an existing music file and adds it to the active timeline.
pub fn add_music_to_project(
    project: &mut crate::model::Project,
    path: &std::path::Path,
    track_id: &str,
    duration: f64,
) -> Result<(), String> {
    use crate::model::{MediaItem, MediaKind};
    use std::sync::Arc;

    if !path.is_file() || !duration.is_finite() || duration <= 0.0 {
        return Err("Invalid music file or duration".into());
    }

    let path = path.canonicalize().map_err(|e| e.to_string())?;
    let path_text = path.to_string_lossy().into_owned();

    let id = project.media.iter()
        .find(|m| m.path == path_text)
        .map(|m| m.id.clone())
        .unwrap_or_else(|| {
            let id = format!("auto-music-{}", project.media.len());
            project.media.push(MediaItem {
                id: id.clone(),
                path: path_text,
                name: path.file_name().unwrap().to_string_lossy().into_owned(),
                duration: Some(duration),
                kind: MediaKind::Audio,
                width: None,
                height: None,
                frame_rate: None,
                frame_rate_fraction: None,
                video_codec: None,
                audio_codec: Some("pcm_s16le".into()),
                has_audio: true,
                audio_tracks: Vec::new(),
                origin: Default::default(),
                placeholder: false,
                color_range: None,
                color_space: Default::default(),
                extra: Default::default(),
            });
            id
        });

    let timeline = project.timelines.iter_mut()
        .find(|t| t.id == project.active_timeline_id)
        .ok_or("Active timeline not found")?;

    let timeline = Arc::make_mut(timeline);
    if !timeline.tracks.iter().any(|t| t.id == track_id) {
        return Err("Audio track not found".into());
    }

    timeline.clips.retain(|c| c.id != "auto-music");
    timeline.clips.push(Arc::new(
        build_music_clip(&id, track_id, duration)
    ));

    Ok(())
}


/// Adds generated video clips and their source media to the active timeline.
/// Source clip media_id values must contain the original absolute media paths.
pub fn apply_montage_to_project(
    project: &mut crate::model::Project,
    media_items: Vec<crate::model::MediaItem>,
    mut clips: Vec<Clip>,
    video_track_id: &str,
) -> Result<usize, String> {
    use std::collections::HashMap;
    use std::sync::Arc;

    if !project.active().tracks.iter().any(|t| t.id == video_track_id) {
        return Err("Video track not found".into());
    }

    let mut ids = HashMap::new();
    for mut item in media_items {
        let path = item.path.clone();
        if let Some(existing) = project.media.iter().find(|m| m.path == path) {
            ids.insert(path, existing.id.clone());
        } else {
            if item.id.is_empty() || project.media.iter().any(|m| m.id == item.id) {
                item.id = format!("auto-video-{}", project.media.len());
            }
            ids.insert(path, item.id.clone());
            project.media.push(item);
        }
    }

    for clip in clips.iter_mut() {
        let id = ids.get(&clip.media_id)
            .ok_or_else(|| format!("Media not registered: {}", clip.media_id))?;
        clip.media_id = id.clone();
        clip.track_id = video_track_id.to_owned();
        clip.kind = crate::model::ClipKind::Video;
    }

    let count = clips.len();
    let timeline = project.active_mut();
    timeline.clips.retain(|c| !c.id.starts_with("auto-"));
    timeline.clips.extend(clips.into_iter().map(Arc::new));

    Ok(count)
}

/// Builds a montage using measured motion and detected audio peaks.
/// Builds a motion-aware montage using measured music beat strengths.
pub fn build_montage_with_audio_analysis(
    sources: &[Source],
    settings: &Settings,
    motion: &std::collections::HashMap<String, Vec<(f64, f64)>>,
    strengths: &[f64],
) -> Vec<Clip> {
    use crate::model::{ClipKey, KeyEase, KeyProperty};

    let mut clips = build_montage(sources, settings);
    let mut used = std::collections::HashMap::<String, Vec<f64>>::new();

    let mut previous_effect = String::new();

    let strong = [
        "capcraft.camera-shake",
        "concat.glitch-transition",
        "concat.glitch-warp",
        "concat.whip-pan",
        "concat.spin",
        "concat.zoom-blur-transition",
        "capcraft.swing-cut",
        "capcraft.roll",
    ];

    let medium = [
        "concat.zoom-transition",
        "concat.push",
        "concat.slide",
        "concat.clock-wipe",
        "concat.linear-wipe",
        "capcraft.pull-in",
        "capcraft.wave-cut",
        "capcraft.split",
        "concat.rgb-split-wipe",
        "concat.shape-wipe",
    ];

    let smooth = [
        "concat.dissolve",
        "concat.blur-dissolve",
        "capcraft.soft-mix",
        "concat.fade-black",
        "capcraft.fade-black",
        "concat.iris",
        "capcraft.ripple",
    ];

    for (i, clip) in clips.iter_mut().enumerate() {
        if let Some(samples) = motion.get(&clip.media_id) {
            if let Some(source) = sources.iter()
                .find(|s| s.media_id == clip.media_id)
            {
                let previous = used.entry(clip.media_id.clone()).or_default();
                clip.source_start = best_motion_start(
                    samples, source.duration, clip.duration, previous
                );
                previous.push(clip.source_start);
            }
        }

        if i > 0 {
            let nearest = settings.beats.iter().enumerate()
                .filter_map(|(index, beat)| {
                    let distance = (beat - clip.start).abs();
                    (distance <= 0.08).then_some((index, distance))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1));

            let strength = nearest
                .and_then(|(index, _)| strengths.get(index).copied())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);

            let preferred: &[&str] = if strength >= 0.72 {
                &strong
            } else if strength >= 0.38 {
                &medium
            } else {
                &smooth
            };

            let available: Vec<&str> = preferred.iter().copied()
                .filter(|id| settings.transition_ids.iter().any(|x| x == id))
                .filter(|id| *id != previous_effect)
                .collect();

            let fallback = preferred.iter().copied()
                .find(|id| settings.transition_ids.iter().any(|x| x == id))
                .unwrap_or("concat.dissolve");

            let id = if available.is_empty() {
                fallback
            } else {
                available[(i + (strength * 100.0) as usize) % available.len()]
            };

            previous_effect = id.to_string();

            let mut params = BTreeMap::new();
            if id == "capcraft.camera-shake" {
                params.insert(
                    "strength".into(),
                    (25.0 + strength * 55.0).clamp(25.0, 80.0)
                );
            }

            clip.transition_in = Some(Transition {
                id: id.into(),
                duration: settings.transition_duration.min(clip.duration),
                params,
            });
        }
    }

    for (i, clip) in clips.iter_mut().enumerate() {
        let (scale_start, scale_end, x_start, x_end) = match i % 4 {
            0 => (1.0, 1.14, 0.0, 0.0),
            1 => (1.14, 1.0, 0.0, 0.0),
            2 => (1.04, 1.16, -0.025, 0.025),
            _ => (1.04, 1.16, 0.025, -0.025),
        };

        clip.keys.extend([
            ClipKey { property: KeyProperty::Scale, at: 0.0, value: scale_start, ease: KeyEase::IN_OUT },
            ClipKey { property: KeyProperty::Scale, at: 1.0, value: scale_end, ease: KeyEase::IN_OUT },
            ClipKey { property: KeyProperty::OffsetX, at: 0.0, value: x_start, ease: KeyEase::IN_OUT },
            ClipKey { property: KeyProperty::OffsetX, at: 1.0, value: x_end, ease: KeyEase::IN_OUT },
        ]);
    }

    clips
}

/// Compatibility wrapper for callers without measured beat strengths.
pub fn build_montage_with_motion(
    sources: &[Source],
    settings: &Settings,
    motion: &std::collections::HashMap<String, Vec<(f64, f64)>>,
) -> Vec<Clip> {
    build_montage_with_audio_analysis(sources, settings, motion, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_music_duration() {
        let sources = vec![
            Source { media_id: "m1".into(), duration: 2.0 },
            Source { media_id: "m2".into(), duration: 2.0 },
        ];

        let settings = Settings {
            beats: vec![],
            music_duration: 5.5,
            clip_duration: 2.0,
            transition_duration: 0.3,
            track_id: "t1".into(),
            transition_ids: vec!["capcraft.camera-shake".into()],
        };

        let clips = build_montage(&sources, &settings);

        assert_eq!(clips.len(), 3);
        assert_eq!(clips.last().unwrap().start + clips.last().unwrap().duration, 5.5);
        assert!(clips[0].transition_in.is_none());
        assert!(clips[1].transition_in.is_some());
    }
}

/// Snaps a proposed video cut to the nearest music beat.
pub fn snap_to_beat(
    proposed_cut: f64,
    beats: &[f64],
    tolerance: f64,
) -> f64 {
    beats
        .iter()
        .copied()
        .filter(|beat| {
            beat.is_finite()
                && (*beat - proposed_cut).abs() <= tolerance
        })
        .min_by(|a, b| {
            (a - proposed_cut)
                .abs()
                .total_cmp(&(b - proposed_cut).abs())
        })
        .unwrap_or(proposed_cut)
}

#[test]
fn video_cut_matches_music_beat() {
    let beats = [0.5, 1.0, 1.5, 2.0, 2.5];
    assert_eq!(snap_to_beat(1.43, &beats, 0.2), 1.5);
}

/// Detects likely beat positions from mono audio samples.
pub fn detect_beats(
    samples: &[f32],
    sample_rate: usize,
) -> Vec<f64> {
    if sample_rate == 0 {
        return Vec::new();
    }

    let window = (sample_rate / 50).max(1);
    let mut previous = 0.0_f32;
    let mut last_beat = -1.0_f64;
    let mut beats = Vec::new();

    for (i, chunk) in samples.chunks(window).enumerate() {
        let energy = chunk.iter()
            .map(|x| x * x)
            .sum::<f32>() / chunk.len() as f32;

        let time = (i * window) as f64 / sample_rate as f64;

        if energy > previous * 1.8
            && energy > 0.002
            && time - last_beat >= 0.2
        {
            beats.push(time);
            last_beat = time;
        }

        previous = energy;
    }

    beats
}

#[test]
fn detects_audio_beats() {
    let rate = 1000;
    let mut audio = vec![0.0_f32; 2000];

    for t in [500, 1000, 1500] {
        for sample in &mut audio[t..t + 20] {
            *sample = 0.8;
        }
    }

    assert_eq!(
        detect_beats(&audio, rate),
        vec![0.5, 1.0, 1.5]
    );
}


/// Estimates normalized audio peak strengths at detected beat positions.
/// Decodes a music file and measures the energy at each detected beat.
pub fn decode_music_beats(path: &std::path::Path) -> Result<Vec<f64>, String> {
    use concat_media::{AudioDecoder, AudioOptions, SampleFormat};
    let options = AudioOptions {
        start: None, duration: None, filters: Vec::new(), rate: 22_050,
        channels: 1, format: SampleFormat::F32, stream: None,
    };
    let mut decoder = AudioDecoder::open(path, &options).map_err(|e| e.to_string())?;
    let samples = decoder.collect_f32().map_err(|e| e.to_string())?;
    Ok(detect_beats(&samples, decoder.rate() as usize))
}

pub fn analyze_music_beats(
    path: &std::path::Path,
    beats: &[f64],
) -> Result<Vec<f64>, String> {
    use concat_media::{AudioDecoder, AudioOptions, SampleFormat};

    let options = AudioOptions {
        start: None,
        duration: None,
        filters: Vec::new(),
        rate: 22_050,
        channels: 1,
        format: SampleFormat::F32,
        stream: None,
    };

    let mut decoder = AudioDecoder::open(path, &options)
        .map_err(|e| format!("Не вдалося відкрити музику: {e}"))?;

    let samples = decoder.collect_f32()
        .map_err(|e| format!("Помилка декодування музики: {e}"))?;

    Ok(beat_strengths(&samples, decoder.rate() as usize, beats))
}

pub fn beat_strengths(samples: &[f32], sample_rate: usize, beats: &[f64]) -> Vec<f64> {
    if sample_rate == 0 || samples.is_empty() {
        return vec![0.0; beats.len()];
    }

    let window = (sample_rate / 50).max(1);
    let mut energies = Vec::new();

    for chunk in samples.chunks(window) {
        let rms = (chunk.iter().map(|x| x * x).sum::<f32>()
            / chunk.len() as f32).sqrt();
        energies.push(rms as f64);
    }

    let max_energy = energies.iter().copied().fold(0.0_f64, f64::max);

    beats.iter().map(|beat| {
        let index = ((*beat * sample_rate as f64) / window as f64).round() as usize;
        let local = index.saturating_sub(1)..=(index + 1).min(energies.len().saturating_sub(1));
        let peak = local.filter_map(|i| energies.get(i).copied()).fold(0.0_f64, f64::max);
        if max_energy > 0.0 { (peak / max_energy).clamp(0.0, 1.0) } else { 0.0 }
    }).collect()
}

/// Reads music beat positions from a text file.
pub fn load_beats(path: &std::path::Path) -> std::io::Result<Vec<f64>> {
    let text = std::fs::read_to_string(path)?;

    Ok(text.lines()
        .filter_map(|line| line.trim().parse::<f64>().ok())
        .filter(|beat| beat.is_finite() && *beat >= 0.0)
        .collect())
}

#[test]
fn montage_cuts_follow_music_beats() {
    let sources = vec![
        Source { media_id: "m1".into(), duration: 10.0 },
    ];

    let settings = Settings {
        beats: vec![1.9, 4.1, 6.0],
        music_duration: 6.0,
        clip_duration: 2.0,
        transition_duration: 0.3,
        track_id: "t1".into(),
        transition_ids: vec![],
    };

    let clips = build_montage(&sources, &settings);

    assert_eq!(clips[1].start, 1.9);
    assert_eq!(clips[2].start, 4.1);
    assert_eq!(clips.last().unwrap().start + clips.last().unwrap().duration, 6.0);
}

#[test]
fn real_music_montage() {
    let path = std::path::PathBuf::from(
        std::env::var("HOME").unwrap()
    ).join("CapCraft/music_beats.txt");

    let beats = load_beats(&path).unwrap();
    let sources = vec![
        Source { media_id: "m1".into(), duration: 30.0 },
        Source { media_id: "m2".into(), duration: 30.0 },
    ];

    let settings = Settings {
        beats: beats.clone(),
        music_duration: 199.96,
        clip_duration: 2.5,
        transition_duration: 0.3,
        track_id: "t1".into(),
        transition_ids: vec![],
    };

    let clips = build_montage(&sources, &settings);

    let synced = clips.iter().skip(1)
        .filter(|clip| beats.iter().any(|b| (b - clip.start).abs() < 0.0001))
        .count();

    println!("Кліпів: {}, синхронізовано: {}", clips.len(), synced);
    assert!(synced > 50);
    assert!((clips.last().unwrap().start + clips.last().unwrap().duration - 199.96).abs() < 0.0001);


}

/// Reads source video paths and durations from a TSV file.
pub fn load_sources(path: &std::path::Path) -> std::io::Result<Vec<Source>> {
    let text = std::fs::read_to_string(path)?;

    Ok(text.lines().filter_map(|line| {
        let (path, duration) = line.split_once('\t')?;
        let duration = duration.parse::<f64>().ok()?;

        if duration.is_finite() && duration > 0.0 {
            Some(Source {
                media_id: path.to_string(),
                duration,
            })
        } else {
            None
        }
    }).collect())
}

#[test]
fn montage_with_real_videos() {
    let home = std::path::PathBuf::from(
        std::env::var("HOME").unwrap()
    ).join("CapCraft");

    let sources = load_sources(&home.join("video_sources.tsv")).unwrap();
    let beats = load_beats(&home.join("music_beats.txt")).unwrap();
    let music_path = std::path::PathBuf::from(std::env::var("HOME").unwrap())
        .join("storage/shared/MusicClip/music/УУУТрішки закрутила.wav");
    let strengths = analyze_music_beats(&music_path, &beats).unwrap();

    let settings = Settings {
        beats: beats.clone(),
        music_duration: 199.96,
        clip_duration: 2.5,
        transition_duration: 0.3,
        track_id: "t1".into(),
        transition_ids: vec!["capcraft.blinds".into(), "capcraft.camera-shake".into(), "capcraft.diamond".into(), "capcraft.doors".into(), "capcraft.fade-black".into(), "capcraft.fade-white".into(), "capcraft.flash-zoom".into(), "capcraft.heart".into(), "capcraft.pull-in".into(), "capcraft.ripple".into(), "capcraft.roll".into(), "capcraft.soft-mix".into(), "capcraft.split".into(), "capcraft.squeeze".into(), "capcraft.star".into(), "capcraft.swing-cut".into(), "capcraft.wave-cut".into(), "concat.blur-dissolve".into(), "concat.clock-wipe".into(), "concat.cube".into(), "concat.dissolve".into(), "concat.fade-black".into(), "concat.fade-white".into(), "concat.film-burn".into(), "concat.glitch-transition".into(), "concat.glitch-warp".into(), "concat.iris".into(), "concat.light-leak-flash".into(), "concat.light-leak-transition".into(), "concat.linear-wipe".into(), "concat.push".into(), "concat.rgb-split-wipe".into(), "concat.shape-wipe".into(), "concat.slide".into(), "concat.spin".into(), "concat.swirl".into(), "concat.whip-pan".into(), "concat.zoom-blur-transition".into(), "concat.zoom-transition".into()],
    };


    let motion = load_motion(&home.join("motion_scores.tsv")).unwrap();
    let clips = build_montage_with_audio_analysis(&sources, &settings, &motion, &strengths);

    println!("Переходів: {}", clips.iter()
        .filter(|c| c.transition_in.is_some()).count());

    let used = clips.iter()
        .map(|c| &c.media_id)
        .collect::<std::collections::HashSet<_>>();

    let synced = clips.iter().skip(1)
        .filter(|c| beats.iter().any(|b| (b - c.start).abs() < 0.0001))
        .count();


    let plan = clips.iter().map(|c| {
        {
            let effect = c.transition_in.as_ref();
            let id = effect.map(|t| t.id.as_str()).unwrap_or("none");
            let duration = effect.map(|t| t.duration).unwrap_or(0.0);
            let strength = effect
                .and_then(|t| t.params.get("strength"))
                .copied()
                .unwrap_or(0.0);

            format!("{}\t{}\t{}\t{}\t{}\t{}\t{}",
                c.media_id, c.source_start, c.start, c.duration,
                id, duration, strength)
        }
    }).collect::<Vec<_>>().join("\n");

    std::fs::write(home.join("montage_plan.tsv"), plan).unwrap();

    println!("Відео з картою руху: {}/{}",
        sources.iter()
            .filter(|s| motion.contains_key(&s.media_id))
            .count(),
        sources.len());

    println!("Моменти з рухом: {}/{}",
        clips.iter()
            .filter(|c| c.source_start > 0.0)
            .count(),
        clips.len());
    println!("План збережено");
    println!("Відео: {}, використано: {}", sources.len(), used.len());
    println!("Фрагментів: {}, синхронізовано: {}", clips.len(), synced);

    assert_eq!(sources.len(), 9);
    assert_eq!(used.len(), 9);
    assert!((clips.last().unwrap().start + clips.last().unwrap().duration - 199.96).abs() < 0.0001);
}

/// Selects the strongest measured motion that fits inside a clip.

pub fn best_motion_start(
    samples: &[(f64, f64)],
    source_duration: f64,
    clip_duration: f64,
    used: &[f64],
) -> f64 {
    let mut candidates = Vec::new();
    let mut t = 0.0;

    while t + clip_duration <= source_duration + 0.00001 {
        let values: Vec<f64> = samples.iter()
            .filter(|(time, _)| *time >= t && *time < t + clip_duration)
            .map(|(_, score)| *score)
            .collect();

        if !values.is_empty() {
            let score = values.iter().sum::<f64>() / values.len() as f64;
            let fresh = used.iter()
                .all(|old| (*old - t).abs() >= clip_duration);
            candidates.push((t, score, fresh));
        }
        t += 0.5;
    }

    candidates.iter()
        .filter(|(_, _, fresh)| *fresh)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .or_else(|| candidates.iter()
            .max_by(|a, b| a.1.total_cmp(&b.1)))
        .map(|(time, _, _)| *time)
        .unwrap_or(0.0)
}

pub fn load_motion(
    path: &std::path::Path,
) -> std::io::Result<std::collections::HashMap<String, Vec<(f64, f64)>>> {
    let text = std::fs::read_to_string(path)?;
    let mut result = std::collections::HashMap::new();

    for line in text.lines() {
        let mut fields = line.split('\t');
        if let (Some(path), Some(time), Some(score)) =
            (fields.next(), fields.next(), fields.next())
        {
            if let (Ok(time), Ok(score)) = (time.parse(), score.parse()) {
                result.entry(path.to_string())
                    .or_insert_with(Vec::new)
                    .push((time, score));
            }
        }
    }

    Ok(result)
}

#[cfg(test)]
#[test]
fn music_clip_properties() {
    let clip = build_music_clip("music-1", "audio-1", 199.96);
    assert_eq!(clip.kind, crate::model::ClipKind::Audio);
    assert_eq!(clip.media_id, "music-1");
    assert_eq!(clip.track_id, "audio-1");
    assert_eq!(clip.start, 0.0);
    assert_eq!(clip.duration, 199.96);
    assert_eq!(clip.volume, 1.0);
}

/// Creates a 4K project with four video lanes and one music lane.
pub fn create_auto_montage_project(
    media_items: Vec<crate::model::MediaItem>,
    clips: Vec<Clip>,
    music_path: &std::path::Path,
    music_duration: f64,
) -> Result<crate::model::Project, String> {
    let mut project = crate::model::Project::with_video(
        crate::model::VideoSettings {
            width: 3840,
            height: 2160,
            rate_num: 30,
            rate_den: 1,
            ..Default::default()
        },
    );

    {
        let timeline = project.active_mut();
        timeline.tracks = (1..=5)
            .map(|n| crate::model::Track {
                id: format!("T{n}"),
                ..Default::default()
            })
            .collect();
    }

    apply_montage_to_project(&mut project, media_items, clips, "T1")?;
    add_music_to_project(&mut project, music_path, "T5", music_duration)?;

    Ok(project)
}


#[cfg(test)]
#[test]
fn motion_montage_adds_zoom_and_pan_keys() {
    let sources = vec![
        Source { media_id: "m1".into(), duration: 10.0 },
    ];
    let settings = Settings {
        beats: vec![],
        music_duration: 5.0,
        clip_duration: 2.0,
        transition_duration: 0.3,
        track_id: "t1".into(),
        transition_ids: vec![],
    };
    let motion = std::collections::HashMap::from([
        ("m1".to_string(), vec![(0.0, 0.1), (2.0, 0.9), (4.0, 0.5)]),
    ]);

    let clips = build_montage_with_motion(&sources, &settings, &motion);
    assert!(!clips.is_empty());

    for clip in &clips {
        assert_eq!(clip.keys.len(), 4);
        assert!(clip.keys.iter().any(|k| k.property == crate::model::KeyProperty::Scale));
        assert!(clip.keys.iter().any(|k| k.property == crate::model::KeyProperty::OffsetX));
        assert!(clip.keys.iter().all(|k| k.ease == crate::model::KeyEase::IN_OUT));
}
    }
