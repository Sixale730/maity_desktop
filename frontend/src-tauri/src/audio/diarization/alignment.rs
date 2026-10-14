//! Temporal attribution only: never rewrites text, timings, or source attribution.
use super::types::*;
use std::collections::{BTreeMap, BTreeSet};

/// A helper consumes 16 kHz PCM. Only one input sample of boundary rounding is allowed.
const SAMPLE_TOLERANCE: f64 = 1.0 / 16_000.0;

/// Channels decoded from one interleaved recording share the same PCM timeline.
/// MP4/AAC container duration can differ from that timeline due to padding and
/// timestamps; it is a preflight estimate, never a result-validation reference.
pub fn validated_channel_duration(channels: &[ChannelTurns]) -> Result<f64, String> {
    let Some(first) = channels.first() else {
        return Err("invalid_channel_duration".into());
    };
    if channels.iter().any(|channel| {
        !channel.duration.is_finite()
            || channel.duration <= 0.0
            || (channel.duration - first.duration).abs() > SAMPLE_TOLERANCE
    }) {
        return Err("invalid_channel_duration".into());
    }
    Ok(channels
        .iter()
        .map(|channel| channel.duration)
        .fold(0.0, f64::max))
}

pub fn normalize_and_align(
    meeting_id: &str,
    generation: i64,
    channels: &[ChannelTurns],
    chunks: &[TranscriptInput],
) -> Result<Enrichment, String> {
    let mut seen = BTreeSet::new();
    let mut raw = Vec::new();
    for input in channels {
        if !seen.insert(input.channel) || !input.duration.is_finite() || input.duration <= 0.0 {
            return Err("invalid_output".into());
        }
        for t in &input.turns {
            if !t.start.is_finite()
                || !t.end.is_finite()
                || t.speaker < 0
                || t.start >= t.end
                || t.start < -SAMPLE_TOLERANCE
                || t.end > input.duration + SAMPLE_TOLERANCE
            {
                return Err("invalid_output".into());
            }
            let start = t.start.max(0.0);
            let end = t.end.min(input.duration);
            if start >= end {
                return Err("invalid_output".into());
            }
            raw.push((input.channel, t.speaker, start, end));
        }
    }
    raw.sort_by(|a, b| {
        a.2.total_cmp(&b.2)
            .then(a.0.cmp(&b.0))
            .then(a.1.cmp(&b.1))
            .then(a.3.total_cmp(&b.3))
    });
    let mut identities: BTreeMap<(Channel, i32), String> = BTreeMap::new();
    let mut counts: BTreeMap<Channel, usize> = BTreeMap::new();
    let mut speakers = Vec::new();
    let mut turns = Vec::new();
    for (channel, cluster, start, end) in raw {
        let id = identities
            .entry((channel, cluster))
            .or_insert_with(|| {
                let count = counts.entry(channel).or_default();
                let id = format!(
                    "{}:{}:{}:{}",
                    meeting_id,
                    generation,
                    channel.as_str(),
                    *count
                );
                *count += 1;
                speakers.push(Speaker {
                    id: id.clone(),
                    channel,
                    display_order: speakers.len() as i64 + 1,
                    display_name: None,
                });
                id
            })
            .clone();
        turns.push(Turn {
            speaker_id: id,
            channel,
            start,
            end,
        });
    }
    let assignments = chunks.iter().map(|chunk| assign(chunk, &turns)).collect();
    Ok(Enrichment {
        speakers,
        turns,
        assignments,
    })
}

fn union_duration(mut intervals: Vec<(f64, f64)>) -> f64 {
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut total = 0.0;
    let mut merged: Option<(f64, f64)> = None;
    for (start, end) in intervals {
        merged = Some(match merged {
            None => (start, end),
            Some((left, right)) if start <= right => (left, right.max(end)),
            Some((left, right)) => {
                total += right - left;
                (start, end)
            }
        });
    }
    total + merged.map_or(0.0, |(start, end)| end - start)
}

fn assign(chunk: &TranscriptInput, turns: &[Turn]) -> Assignment {
    let mut result = Assignment {
        transcript_id: chunk.id.clone(),
        assignment: "unknown".into(),
        speaker_id: None,
        coverage: 0.0,
    };
    let (Some(start), Some(end), Some(channel)) = (
        chunk.start,
        chunk.end,
        Channel::from_source(chunk.source_type.as_deref()),
    ) else {
        return result;
    };
    if !start.is_finite() || !end.is_finite() || start < 0.0 || start >= end {
        return result;
    }
    let mut by_speaker: BTreeMap<&str, Vec<(f64, f64)>> = BTreeMap::new();
    let mut all = Vec::new();
    for turn in turns.iter().filter(|t| t.channel == channel) {
        let intersection = (start.max(turn.start), end.min(turn.end));
        if intersection.0 < intersection.1 {
            by_speaker
                .entry(&turn.speaker_id)
                .or_default()
                .push(intersection);
            all.push(intersection);
        }
    }
    let union = union_duration(all);
    result.coverage = (union / (end - start)).clamp(0.0, 1.0);
    if union == 0.0 || result.coverage < 0.5 {
        return result;
    }
    let mut shares: Vec<_> = by_speaker
        .into_iter()
        .map(|(id, intervals)| (id, union_duration(intervals) / union))
        .collect();
    shares.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    if shares[0].1 >= 0.8 && shares.iter().skip(1).all(|(_, share)| *share <= 0.2) {
        result.assignment = "assigned".into();
        result.speaker_id = Some(shares[0].0.into());
    } else {
        result.assignment = "mixed".into();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_pcm_duration_despite_container_padding_but_rejects_channel_mismatch() {
        // Regression: a real MP4 advertises 261.62s, but decoding yields
        // 4,190,891 mono frames. Rejecting their 0.31s difference discarded
        // successful inference and caused three identical expensive retries.
        let container_duration = 261.62;
        let pcm_duration = 4_190_891.0 / 16_000.0;
        assert!(pcm_duration - container_duration > 0.1);
        let mut channels = vec![
            ChannelTurns {
                channel: Channel::Microphone,
                duration: pcm_duration,
                turns: vec![],
            },
            ChannelTurns {
                channel: Channel::System,
                duration: pcm_duration,
                turns: vec![],
            },
        ];
        assert_eq!(validated_channel_duration(&channels).unwrap(), pcm_duration);
        assert_eq!(
            validated_channel_duration(&channels[..1]).unwrap(),
            pcm_duration
        );
        channels[1].duration += 0.5 / 16_000.0;
        assert!(validated_channel_duration(&channels).is_ok());
        channels[1].duration += 0.1;
        assert_eq!(
            validated_channel_duration(&channels).unwrap_err(),
            "invalid_channel_duration"
        );
        channels[1].duration = f64::NAN;
        assert!(validated_channel_duration(&channels).is_err());
        assert!(validated_channel_duration(&[]).is_err());
    }
    fn chunk(source: &str, start: f64, end: f64) -> TranscriptInput {
        TranscriptInput {
            id: "row".into(),
            text: "Unchanged text".into(),
            source_type: Some(source.into()),
            start: Some(start),
            end: Some(end),
        }
    }
    fn input(channel: Channel, turns: &[(f64, f64, i32)]) -> ChannelTurns {
        ChannelTurns {
            channel,
            duration: 10.0,
            turns: turns
                .iter()
                .map(|&(start, end, speaker)| RawTurn {
                    start,
                    end,
                    speaker,
                })
                .collect(),
        }
    }
    #[test]
    fn channels_are_distinct_and_ties_are_microphone_first() {
        let result = normalize_and_align(
            "m",
            2,
            &[
                input(Channel::System, &[(0., 10., 0)]),
                input(Channel::Microphone, &[(0., 10., 0)]),
            ],
            &[chunk("user", 0., 10.), chunk("interlocutor", 0., 10.)],
        )
        .unwrap();
        assert_eq!(result.speakers[0].channel, Channel::Microphone);
        assert_ne!(
            result.assignments[0].speaker_id,
            result.assignments[1].speaker_id
        );
    }
    #[test]
    fn intersections_are_unioned_not_double_counted() {
        let result = normalize_and_align(
            "m",
            1,
            &[input(
                Channel::Microphone,
                &[(0., 4., 3), (2., 4., 3), (4., 10., 7)],
            )],
            &[chunk("user", 0., 10.)],
        )
        .unwrap();
        assert_eq!(result.assignments[0].assignment, "mixed");
        assert_eq!(result.assignments[0].coverage, 1.0);
    }
    #[test]
    fn simultaneous_speakers_are_mixed_even_with_dominant_coverage() {
        let result = normalize_and_align(
            "m",
            1,
            &[input(Channel::Microphone, &[(0., 10., 0), (5., 8., 1)])],
            &[chunk("user", 0., 10.)],
        )
        .unwrap();
        assert_eq!(result.assignments[0].assignment, "mixed");
        assert_eq!(result.turns.len(), 2);
    }
    #[test]
    fn exact_thresholds_and_insufficient_coverage() {
        let result = normalize_and_align(
            "m",
            1,
            &[input(Channel::Microphone, &[(0., 4., 0), (4., 5., 1)])],
            &[
                chunk("user", 0., 10.),
                chunk("user", 0., 10.1),
                chunk("unknown", 0., 10.),
                chunk("user", 2., 2.),
            ],
        )
        .unwrap();
        assert_eq!(result.assignments[0].assignment, "assigned");
        assert!(result.assignments[1..]
            .iter()
            .all(|a| a.assignment == "unknown"));
    }
    #[test]
    fn rejects_malformed_intervals_and_clamps_one_sample_rounding() {
        for (start, end) in [
            (f64::NAN, 1.),
            (0., f64::INFINITY),
            (-0.01, 1.),
            (1., 1.),
            (0., 10.01),
        ] {
            assert!(normalize_and_align(
                "m",
                1,
                &[input(Channel::System, &[(start, end, 0)])],
                &[]
            )
            .is_err());
        }
        let result = normalize_and_align(
            "m",
            1,
            &[input(
                Channel::System,
                &[(-SAMPLE_TOLERANCE, 10. + SAMPLE_TOLERANCE, 0)],
            )],
            &[],
        )
        .unwrap();
        assert_eq!((result.turns[0].start, result.turns[0].end), (0., 10.));
    }
    #[test]
    fn labels_depend_on_first_appearance_not_raw_cluster_number() {
        let result = normalize_and_align(
            "m",
            3,
            &[input(Channel::System, &[(5., 8., 0), (0., 4., 90)])],
            &[],
        )
        .unwrap();
        assert_eq!(result.speakers[0].id, "m:3:system:0");
        assert_eq!(result.turns[0].start, 0.);
    }
}
