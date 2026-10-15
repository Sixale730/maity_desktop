//! Owner-scoped, generation-checked local enrichment. Callers hold the account
//! read guard during mutations and revalidate audio identity before publication.
use super::types::*;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection, SqlitePool};

fn db_error(_: sqlx::Error) -> String {
    "diarization_database_error".into()
}

/// Length-prefix every field; missing values differ from empty strings and zero.
pub fn transcript_fingerprint(rows: &[TranscriptInput]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"diarization-transcript-v1");
    for row in rows {
        for field in [
            Some(row.id.as_str()),
            Some(row.text.as_str()),
            row.source_type.as_deref(),
        ] {
            match field {
                Some(s) => {
                    hash.update([1]);
                    hash.update((s.len() as u64).to_le_bytes());
                    hash.update(s.as_bytes());
                }
                None => hash.update([0]),
            }
        }
        for time in [row.start, row.end] {
            match time {
                Some(t) => {
                    hash.update([1]);
                    hash.update(t.to_bits().to_le_bytes());
                }
                None => hash.update([0]),
            }
        }
    }
    format!("{:x}", hash.finalize())
}

async fn owned(conn: &mut SqliteConnection, user: &str, meeting: &str) -> Result<(), String> {
    if user.is_empty() {
        return Err("not_authenticated".into());
    }
    let exists: i64 =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM meetings WHERE id=? AND user_id=?)")
            .bind(meeting)
            .bind(user)
            .fetch_one(conn)
            .await
            .map_err(db_error)?;
    if exists == 0 {
        Err("meeting_not_found".into())
    } else {
        Ok(())
    }
}

async fn input_conn(
    conn: &mut SqliteConnection,
    user: &str,
    meeting: &str,
) -> Result<MeetingInput, String> {
    owned(conn, user, meeting).await?;
    let folder_path: Option<String> =
        sqlx::query_scalar("SELECT folder_path FROM meetings WHERE id=? AND user_id=?")
            .bind(meeting)
            .bind(user)
            .fetch_one(&mut *conn)
            .await
            .map_err(db_error)?;
    // rowid preserves persisted insertion/sequence order even when intervals overlap.
    let transcripts = sqlx::query_as::<_,TranscriptInput>("SELECT id,transcript AS text,speaker AS source_type,audio_start_time AS start,audio_end_time AS end FROM transcripts WHERE meeting_id=? ORDER BY rowid")
        .bind(meeting).fetch_all(&mut *conn).await.map_err(db_error)?;
    Ok(MeetingInput {
        folder_path,
        transcript_fingerprint: transcript_fingerprint(&transcripts),
        transcripts,
    })
}

pub async fn load_input(
    pool: &SqlitePool,
    user: &str,
    meeting: &str,
) -> Result<MeetingInput, String> {
    let mut tx = pool.begin().await.map_err(db_error)?;
    let input = input_conn(&mut tx, user, meeting).await?;
    tx.commit().await.map_err(db_error)?;
    Ok(input)
}

async fn latest(
    conn: &mut SqliteConnection,
    user: &str,
    meeting: &str,
) -> Result<Option<Job>, String> {
    sqlx::query_as("SELECT * FROM diarization_jobs WHERE user_id=? AND meeting_id=? ORDER BY generation DESC LIMIT 1")
        .bind(user).bind(meeting).fetch_optional(conn).await.map_err(db_error)
}

pub async fn status(pool: &SqlitePool, user: &str, meeting: &str) -> Result<Option<Job>, String> {
    let mut tx = pool.begin().await.map_err(db_error)?;
    owned(&mut tx, user, meeting).await?;
    latest(&mut tx, user, meeting).await
}

pub async fn enqueue(pool: &SqlitePool, request: EnqueueRequest<'_>) -> Result<Job, String> {
    let r = request;
    if !matches!(r.channels, "microphone" | "system" | "both") {
        return Err("invalid_channels".into());
    }
    if [
        r.audio_fingerprint,
        r.transcript_fingerprint,
        r.config_fingerprint,
    ]
    .iter()
    .any(|s| s.is_empty())
    {
        return Err("invalid_fingerprint".into());
    }
    let mut tx = pool.begin().await.map_err(db_error)?;
    // Acquire the SQLite writer reservation before reading the generation.
    sqlx::query("UPDATE meetings SET id=id WHERE id=? AND user_id=?")
        .bind(r.meeting_id)
        .bind(r.user_id)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    let input = input_conn(&mut tx, r.user_id, r.meeting_id).await?;
    if input.transcripts.is_empty() || input.transcript_fingerprint != r.transcript_fingerprint {
        return Err("stale_transcript".into());
    }
    let previous = latest(&mut tx, r.user_id, r.meeting_id).await?;
    if let Some(job) = &previous {
        let identical = job.channels == r.channels
            && job.audio_fingerprint == r.audio_fingerprint
            && job.transcript_fingerprint == r.transcript_fingerprint
            && job.config_fingerprint == r.config_fingerprint;
        if identical && !r.reprocess {
            if matches!(job.status.as_str(), "pending" | "processing" | "done") {
                return Ok(job.clone());
            }
            sqlx::query("UPDATE diarization_jobs SET status='pending',attempts=0,error_code=NULL,updated_at=datetime('now') WHERE id=?")
                .bind(&job.id).execute(&mut *tx).await.map_err(db_error)?;
            let refreshed = latest(&mut tx, r.user_id, r.meeting_id).await?.unwrap();
            tx.commit().await.map_err(db_error)?;
            return Ok(refreshed);
        }
    }
    sqlx::query("UPDATE diarization_jobs SET status='cancelled',error_code='superseded',updated_at=datetime('now') WHERE user_id=? AND meeting_id=? AND status IN ('pending','processing')")
        .bind(r.user_id).bind(r.meeting_id).execute(&mut *tx).await.map_err(db_error)?;
    let id = uuid::Uuid::new_v4().to_string();
    let generation = previous.map_or(1, |j| j.generation + 1);
    sqlx::query("INSERT INTO diarization_jobs(id,user_id,meeting_id,generation,channels,audio_fingerprint,transcript_fingerprint,config_fingerprint,status) VALUES(?,?,?,?,?,?,?,?,'pending')")
        .bind(&id).bind(r.user_id).bind(r.meeting_id).bind(generation).bind(r.channels).bind(r.audio_fingerprint).bind(r.transcript_fingerprint).bind(r.config_fingerprint)
        .execute(&mut *tx).await.map_err(db_error)?;
    let job = latest(&mut tx, r.user_id, r.meeting_id).await?.unwrap();
    tx.commit().await.map_err(db_error)?;
    Ok(job)
}

pub async fn next_pending(pool: &SqlitePool, user: &str) -> Result<Option<Job>, String> {
    sqlx::query_as("SELECT j.* FROM diarization_jobs j JOIN meetings m ON m.id=j.meeting_id AND m.user_id=j.user_id WHERE j.user_id=? AND j.status='pending' AND j.attempts<3 ORDER BY j.updated_at,j.created_at,j.id LIMIT 1")
        .bind(user).fetch_optional(pool).await.map_err(db_error)
}

pub async fn claim(pool: &SqlitePool, user: &str, id: &str) -> Result<bool, String> {
    Ok(sqlx::query("UPDATE diarization_jobs SET status='processing',attempts=attempts+1,error_code=NULL,updated_at=datetime('now') WHERE id=? AND user_id=? AND status='pending' AND attempts<3 AND EXISTS(SELECT 1 FROM meetings m WHERE m.id=meeting_id AND m.user_id=?)")
        .bind(id).bind(user).bind(user).execute(pool).await.map_err(db_error)?.rows_affected()==1)
}

/// Only bounded machine-readable codes enter persistence, never helper stderr or paths.
fn code(reason: &str) -> &str {
    match reason {
        "waiting_resources"
        | "recording_active"
        | "asr_pending"
        | "memory_pressure"
        | "user_returned"
        | "preempted"
        | "account_changed"
        | "cancelled"
        | "missing_audio"
        | "unavailable_channel_mapping"
        | "unsupported_duration"
        | "model_missing"
        | "model_corrupt"
        | "helper_failed"
        | "helper_crash"
        | "watchdog_timeout"
        | "invalid_output"
        | "invalid_helper_duration"
        | "invalid_helper_identity"
        | "invalid_helper_output"
        | "invalid_channel_duration"
        | "protocol_error"
        | "process_output_limit"
        | "decode_failed"
        | "stale_transcript"
        | "stale_config"
        | "stale_audio"
        | "interrupted"
        | "database_error"
        | "disk_full"
        | "superseded"
        | "helper_unavailable" => reason,
        _ => "helper_failed",
    }
}

pub async fn defer(pool: &SqlitePool, user: &str, id: &str, reason: &str) -> Result<bool, String> {
    Ok(sqlx::query("UPDATE diarization_jobs SET status='pending',attempts=CASE WHEN status='processing' THEN MAX(0,attempts-1) ELSE attempts END,error_code=?,updated_at=datetime('now') WHERE id=? AND user_id=? AND status IN ('pending','processing') AND EXISTS(SELECT 1 FROM meetings m WHERE m.id=meeting_id AND m.user_id=?)")
        .bind(code(reason)).bind(id).bind(user).bind(user).execute(pool).await.map_err(db_error)?.rows_affected()==1)
}

pub async fn fail(pool: &SqlitePool, user: &str, id: &str, reason: &str) -> Result<bool, String> {
    let deterministic = matches!(
        reason,
        "invalid_helper_duration"
            | "invalid_helper_identity"
            | "invalid_helper_output"
            | "invalid_channel_duration"
            | "protocol_error"
            | "invalid_output"
            | "process_output_limit"
    );
    Ok(sqlx::query("UPDATE diarization_jobs SET status=CASE WHEN ? OR attempts>=3 THEN 'failed' ELSE 'pending' END,error_code=?,updated_at=datetime('now') WHERE id=? AND user_id=? AND status='processing' AND EXISTS(SELECT 1 FROM meetings m WHERE m.id=meeting_id AND m.user_id=?)")
        .bind(deterministic).bind(code(reason)).bind(id).bind(user).bind(user).execute(pool).await.map_err(db_error)?.rows_affected()==1)
}

pub async fn skip(pool: &SqlitePool, user: &str, id: &str, reason: &str) -> Result<bool, String> {
    Ok(sqlx::query("UPDATE diarization_jobs SET status='skipped',error_code=?,updated_at=datetime('now') WHERE id=? AND user_id=? AND status IN ('pending','processing') AND EXISTS(SELECT 1 FROM meetings m WHERE m.id=meeting_id AND m.user_id=?)")
        .bind(code(reason)).bind(id).bind(user).bind(user).execute(pool).await.map_err(db_error)?.rows_affected()==1)
}

pub async fn cancel(pool: &SqlitePool, user: &str, meeting: &str) -> Result<bool, String> {
    let mut tx = pool.begin().await.map_err(db_error)?;
    owned(&mut tx, user, meeting).await?;
    let changed=sqlx::query("UPDATE diarization_jobs SET status='cancelled',error_code='cancelled',updated_at=datetime('now') WHERE meeting_id=? AND user_id=? AND status IN ('pending','processing')")
        .bind(meeting).bind(user).execute(&mut *tx).await.map_err(db_error)?.rows_affected()>0;
    tx.commit().await.map_err(db_error)?;
    Ok(changed)
}

/// Worker completion is scoped to its own generation. A rerun may already have
/// enqueued a replacement after native resources were released.
pub async fn cancel_job(pool: &SqlitePool, user: &str, id: &str) -> Result<bool, String> {
    Ok(sqlx::query("UPDATE diarization_jobs SET status='cancelled',error_code='cancelled',updated_at=datetime('now') WHERE id=? AND user_id=? AND status='processing' AND EXISTS(SELECT 1 FROM meetings m WHERE m.id=meeting_id AND m.user_id=?)")
        .bind(id).bind(user).bind(user).execute(pool).await.map_err(db_error)?.rows_affected()==1)
}

/// Call once during startup, before starting any new inference. Claim already
/// counted the interrupted attempt; intentional deferrals explicitly refund it.
pub async fn recover(pool: &SqlitePool, user: &str) -> Result<u64, String> {
    Ok(sqlx::query("UPDATE diarization_jobs SET status=CASE WHEN attempts>=3 THEN 'failed' ELSE 'pending' END,error_code='interrupted',updated_at=datetime('now') WHERE user_id=? AND status='processing' AND EXISTS(SELECT 1 FROM meetings m WHERE m.id=meeting_id AND m.user_id=?)")
        .bind(user).bind(user).execute(pool).await.map_err(db_error)?.rows_affected())
}

#[allow(clippy::too_many_arguments)]
pub async fn publish(
    pool: &SqlitePool,
    user: &str,
    job: &Job,
    enrichment: &Enrichment,
    engine_version: &str,
    model_version: &str,
    duration: f64,
    current_audio_fingerprint: &str,
) -> Result<(), String> {
    if job.user_id != user {
        return Err("meeting_not_found".into());
    }
    if current_audio_fingerprint != job.audio_fingerprint {
        return Err("stale_audio".into());
    }
    if !duration.is_finite() || duration <= 0.0 {
        return Err("invalid_output".into());
    }
    let mut tx = pool.begin().await.map_err(db_error)?;
    let changed=sqlx::query("UPDATE diarization_jobs SET status='done',error_code=NULL,updated_at=datetime('now') WHERE id=? AND user_id=? AND generation=? AND status='processing' AND generation=(SELECT MAX(generation) FROM diarization_jobs WHERE meeting_id=?)")
        .bind(&job.id).bind(user).bind(job.generation).bind(&job.meeting_id).execute(&mut *tx).await.map_err(db_error)?.rows_affected();
    if changed != 1 {
        return Err("stale_generation".into());
    }
    let input = input_conn(&mut tx, user, &job.meeting_id).await?;
    if input.transcript_fingerprint != job.transcript_fingerprint {
        return Err("stale_transcript".into());
    }
    let actual: std::collections::BTreeSet<_> = enrichment
        .assignments
        .iter()
        .map(|a| a.transcript_id.as_str())
        .collect();
    let expected: std::collections::BTreeSet<_> =
        input.transcripts.iter().map(|r| r.id.as_str()).collect();
    if actual != expected || actual.len() != enrichment.assignments.len() {
        return Err("invalid_output".into());
    }
    sqlx::query("DELETE FROM diarization_results WHERE meeting_id=? AND user_id=?")
        .bind(&job.meeting_id)
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    sqlx::query("INSERT INTO diarization_results(id,meeting_id,user_id,generation,transcript_fingerprint,audio_fingerprint,config_fingerprint,engine_version,model_version,alignment_version,duration) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
        .bind(&job.id).bind(&job.meeting_id).bind(user).bind(job.generation).bind(&job.transcript_fingerprint).bind(&job.audio_fingerprint).bind(&job.config_fingerprint).bind(engine_version).bind(model_version).bind(ALIGNMENT_VERSION).bind(duration)
        .execute(&mut *tx).await.map_err(db_error)?;
    for speaker in &enrichment.speakers {
        if (job.channels != "both" && job.channels != speaker.channel.as_str())
            || !speaker.id.starts_with(&format!(
                "{}:{}:{}:",
                job.meeting_id,
                job.generation,
                speaker.channel.as_str()
            ))
            || speaker.display_name.is_some()
        {
            return Err("invalid_output".into());
        }
        sqlx::query("INSERT INTO diarization_speakers(result_id,id,channel,display_order,display_name) VALUES(?,?,?,?,?)")
            .bind(&job.id).bind(&speaker.id).bind(speaker.channel.as_str()).bind(speaker.display_order).bind(&speaker.display_name).execute(&mut *tx).await.map_err(db_error)?;
    }
    for turn in &enrichment.turns {
        if !turn.start.is_finite()
            || !turn.end.is_finite()
            || turn.start < 0.0
            || turn.start >= turn.end
            || turn.end > duration
        {
            return Err("invalid_output".into());
        }
        if !enrichment
            .speakers
            .iter()
            .any(|s| s.id == turn.speaker_id && s.channel == turn.channel)
        {
            return Err("invalid_output".into());
        }
        sqlx::query(
            "INSERT INTO diarization_turns(result_id,speaker_id,start,end) VALUES(?,?,?,?)",
        )
        .bind(&job.id)
        .bind(&turn.speaker_id)
        .bind(turn.start)
        .bind(turn.end)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    }
    for assignment in &enrichment.assignments {
        if !assignment.coverage.is_finite() {
            return Err("invalid_output".into());
        }
        if let Some(speaker_id) = &assignment.speaker_id {
            let transcript = input
                .transcripts
                .iter()
                .find(|t| t.id == assignment.transcript_id)
                .ok_or("invalid_output")?;
            if !enrichment.speakers.iter().any(|s| {
                s.id == *speaker_id
                    && Some(s.channel) == Channel::from_source(transcript.source_type.as_deref())
            }) {
                return Err("invalid_output".into());
            }
        }
        sqlx::query("INSERT INTO transcript_speaker_assignments(result_id,transcript_id,assignment,speaker_id,coverage) VALUES(?,?,?,?,?)")
            .bind(&job.id).bind(&assignment.transcript_id).bind(&assignment.assignment).bind(&assignment.speaker_id).bind(assignment.coverage).execute(&mut *tx).await.map_err(db_error)?;
    }
    tx.commit().await.map_err(db_error)
}

pub async fn get_result(
    pool: &SqlitePool,
    user: &str,
    meeting: &str,
) -> Result<Option<DiarizationResult>, String> {
    let mut tx = pool.begin().await.map_err(db_error)?;
    let input = input_conn(&mut tx, user, meeting).await?;
    let Some(row)=sqlx::query("SELECT * FROM diarization_results WHERE meeting_id=? AND user_id=? AND transcript_fingerprint=?")
        .bind(meeting).bind(user).bind(&input.transcript_fingerprint).fetch_optional(&mut *tx).await.map_err(db_error)? else {return Ok(None);};
    let id: String = row.get("id");
    let speaker_rows =
        sqlx::query("SELECT * FROM diarization_speakers WHERE result_id=? ORDER BY display_order")
            .bind(&id)
            .fetch_all(&mut *tx)
            .await
            .map_err(db_error)?;
    let speakers: Vec<Speaker> = speaker_rows
        .iter()
        .map(|r| Speaker {
            id: r.get("id"),
            channel: if r.get::<String, _>("channel") == "microphone" {
                Channel::Microphone
            } else {
                Channel::System
            },
            display_order: r.get("display_order"),
            display_name: r.get("display_name"),
        })
        .collect();
    let turn_rows=sqlx::query("SELECT t.*,s.channel FROM diarization_turns t JOIN diarization_speakers s ON s.result_id=t.result_id AND s.id=t.speaker_id WHERE t.result_id=? ORDER BY t.start,s.display_order,t.end").bind(&id).fetch_all(&mut *tx).await.map_err(db_error)?;
    let turns = turn_rows
        .iter()
        .map(|r| Turn {
            speaker_id: r.get("speaker_id"),
            channel: if r.get::<String, _>("channel") == "microphone" {
                Channel::Microphone
            } else {
                Channel::System
            },
            start: r.get("start"),
            end: r.get("end"),
        })
        .collect();
    let assignment_rows=sqlx::query("SELECT a.* FROM transcript_speaker_assignments a JOIN transcripts t ON t.id=a.transcript_id WHERE a.result_id=? ORDER BY t.rowid").bind(&id).fetch_all(&mut *tx).await.map_err(db_error)?;
    let assignments = assignment_rows
        .iter()
        .map(|r| Assignment {
            transcript_id: r.get("transcript_id"),
            assignment: r.get("assignment"),
            speaker_id: r.get("speaker_id"),
            coverage: r.get("coverage"),
        })
        .collect();
    Ok(Some(DiarizationResult {
        id,
        meeting_id: meeting.into(),
        generation: row.get("generation"),
        transcript_fingerprint: row.get("transcript_fingerprint"),
        audio_fingerprint: row.get("audio_fingerprint"),
        config_fingerprint: row.get("config_fingerprint"),
        engine_version: row.get("engine_version"),
        model_version: row.get("model_version"),
        alignment_version: row.get("alignment_version"),
        duration: row.get("duration"),
        completed_at: row.get("completed_at"),
        transcripts: input.transcripts,
        enrichment: Enrichment {
            speakers,
            turns,
            assignments,
        },
    }))
}

pub async fn rename(
    pool: &SqlitePool,
    user: &str,
    meeting: &str,
    result_id: &str,
    speaker_id: &str,
    name: &str,
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("invalid_speaker_name".into());
    }
    let mut tx = pool.begin().await.map_err(db_error)?;
    sqlx::query("UPDATE meetings SET id=id WHERE id=? AND user_id=?")
        .bind(meeting)
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    let input = input_conn(&mut tx, user, meeting).await?;
    let changed=sqlx::query("UPDATE diarization_speakers SET display_name=? WHERE result_id=? AND id=? AND EXISTS(SELECT 1 FROM diarization_results r WHERE r.id=result_id AND r.meeting_id=? AND r.user_id=? AND r.transcript_fingerprint=?)")
        .bind(name).bind(result_id).bind(speaker_id).bind(meeting).bind(user).bind(&input.transcript_fingerprint).execute(&mut *tx).await.map_err(db_error)?.rows_affected();
    if changed != 1 {
        return Err("stale_generation".into());
    }
    tx.commit().await.map_err(db_error)
}

#[cfg(test)]
mod tests {
    use super::super::alignment::normalize_and_align;
    use super::*;

    async fn fixture() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql("PRAGMA foreign_keys=ON; CREATE TABLE meetings(id TEXT PRIMARY KEY,user_id TEXT,folder_path TEXT); CREATE TABLE transcripts(id TEXT PRIMARY KEY,meeting_id TEXT REFERENCES meetings(id) ON DELETE CASCADE,transcript TEXT,speaker TEXT,audio_start_time REAL,audio_end_time REAL); INSERT INTO meetings VALUES('m','u','recording'); INSERT INTO transcripts VALUES('t','m','original words','user',0,10);").execute(&pool).await.unwrap();
        sqlx::raw_sql(include_str!(
            "../../../migrations/20261014000000_add_local_diarization.sql"
        ))
        .execute(&pool)
        .await
        .unwrap();
        pool
    }
    async fn queue(pool: &SqlitePool, reprocess: bool) -> Job {
        let input = load_input(pool, "u", "m").await.unwrap();
        enqueue(
            pool,
            EnqueueRequest {
                user_id: "u",
                meeting_id: "m",
                channels: "both",
                audio_fingerprint: "audio",
                transcript_fingerprint: &input.transcript_fingerprint,
                config_fingerprint: "config",
                reprocess,
            },
        )
        .await
        .unwrap()
    }
    async fn result(pool: &SqlitePool, job: &Job) -> Enrichment {
        let input = load_input(pool, "u", "m").await.unwrap();
        normalize_and_align(
            "m",
            job.generation,
            &[ChannelTurns {
                channel: Channel::Microphone,
                duration: 10.,
                turns: vec![RawTurn {
                    start: 0.,
                    end: 10.,
                    speaker: 0,
                }],
            }],
            &input.transcripts,
        )
        .unwrap()
    }
    async fn complete(pool: &SqlitePool, job: &Job) {
        assert!(claim(pool, "u", &job.id).await.unwrap());
        publish(
            pool,
            "u",
            job,
            &result(pool, job).await,
            "sherpa-test",
            "pack-test",
            10.,
            "audio",
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn idempotency_claim_recovery_and_bounded_retries() {
        let pool = fixture().await;
        let first = queue(&pool, false).await;
        assert_eq!(first.id, queue(&pool, false).await.id);
        assert!(claim(&pool, "u", &first.id).await.unwrap());
        assert!(!claim(&pool, "u", &first.id).await.unwrap());
        assert!(defer(&pool, "u", &first.id, "memory_pressure")
            .await
            .unwrap());
        assert_eq!(status(&pool, "u", "m").await.unwrap().unwrap().attempts, 0);
        for attempt in 1..=MAX_ATTEMPTS {
            assert!(claim(&pool, "u", &first.id).await.unwrap());
            recover(&pool, "u").await.unwrap();
            assert_eq!(
                status(&pool, "u", "m").await.unwrap().unwrap().attempts,
                attempt
            );
        }
        assert_eq!(
            status(&pool, "u", "m").await.unwrap().unwrap().status,
            "failed"
        );
        assert!(next_pending(&pool, "u").await.unwrap().is_none());
        let retry = queue(&pool, false).await;
        assert_eq!(retry.id, first.id);
        assert_eq!(retry.attempts, 0);
    }

    #[tokio::test]
    async fn previous_result_survives_failed_replacement_and_names_are_generation_scoped() {
        let pool = fixture().await;
        let first = queue(&pool, false).await;
        complete(&pool, &first).await;
        let old = get_result(&pool, "u", "m").await.unwrap().unwrap();
        rename(
            &pool,
            "u",
            "m",
            &old.id,
            &old.enrichment.speakers[0].id,
            "  Alicia  ",
        )
        .await
        .unwrap();
        let second = queue(&pool, true).await;
        assert!(claim(&pool, "u", &second.id).await.unwrap());
        let mut invalid = result(&pool, &second).await;
        invalid.turns[0].speaker_id = "missing".into();
        assert!(
            publish(&pool, "u", &second, &invalid, "test", "test", 10., "audio")
                .await
                .is_err()
        );
        let retained = get_result(&pool, "u", "m").await.unwrap().unwrap();
        assert_eq!(retained.id, first.id);
        assert_eq!(
            retained.enrichment.speakers[0].display_name.as_deref(),
            Some("Alicia")
        );
        publish(
            &pool,
            "u",
            &second,
            &result(&pool, &second).await,
            "test",
            "test",
            10.,
            "audio",
        )
        .await
        .unwrap();
        let new = get_result(&pool, "u", "m").await.unwrap().unwrap();
        assert_eq!(new.id, second.id);
        assert!(new.enrichment.speakers[0].display_name.is_none());
        assert!(rename(
            &pool,
            "u",
            "m",
            &old.id,
            &old.enrichment.speakers[0].id,
            "Changed"
        )
        .await
        .is_err());
        assert_eq!(queue(&pool, false).await.id, second.id);
    }

    #[tokio::test]
    async fn outdated_configuration_stops_and_requeues_as_new_generation() {
        let pool = fixture().await;
        let original = queue(&pool, false).await;
        complete(&pool, &original).await;
        let outdated = queue(&pool, true).await;
        assert!(claim(&pool, "u", &outdated.id).await.unwrap());
        assert!(skip(&pool, "u", &outdated.id, "stale_config")
            .await
            .unwrap());
        let skipped = status(&pool, "u", "m").await.unwrap().unwrap();
        assert_eq!(skipped.status, "skipped");
        assert_eq!(skipped.error_code.as_deref(), Some("stale_config"));
        assert!(next_pending(&pool, "u").await.unwrap().is_none());
        assert_eq!(
            get_result(&pool, "u", "m").await.unwrap().unwrap().id,
            original.id
        );
        let input = load_input(&pool, "u", "m").await.unwrap();
        let replacement = enqueue(
            &pool,
            EnqueueRequest {
                user_id: "u",
                meeting_id: "m",
                channels: &outdated.channels,
                audio_fingerprint: &outdated.audio_fingerprint,
                transcript_fingerprint: &input.transcript_fingerprint,
                config_fingerprint: "updated-config",
                reprocess: false,
            },
        )
        .await
        .unwrap();
        assert_ne!(replacement.id, outdated.id);
        assert_eq!(replacement.generation, outdated.generation + 1);
        assert_eq!(replacement.config_fingerprint, "updated-config");
    }

    #[tokio::test]
    async fn deterministic_failures_stop_after_one_attempt_and_explicit_retry_resets_budget() {
        let pool = fixture().await;
        let original = queue(&pool, false).await;
        complete(&pool, &original).await;
        let job = queue(&pool, true).await;
        for reason in [
            "invalid_helper_duration",
            "invalid_helper_identity",
            "invalid_helper_output",
            "invalid_channel_duration",
            "protocol_error",
            "invalid_output",
            "process_output_limit",
        ] {
            assert!(claim(&pool, "u", &job.id).await.unwrap());
            assert!(fail(&pool, "u", &job.id, reason).await.unwrap());
            let failed = status(&pool, "u", "m").await.unwrap().unwrap();
            assert_eq!(failed.status, "failed");
            assert_eq!(failed.attempts, 1);
            assert_eq!(failed.error_code.as_deref(), Some(reason));
            assert!(next_pending(&pool, "u").await.unwrap().is_none());
            assert_eq!(
                get_result(&pool, "u", "m").await.unwrap().unwrap().id,
                original.id
            );
            let retry = queue(&pool, false).await;
            assert_eq!(retry.id, job.id);
            assert_eq!(retry.status, "pending");
            assert_eq!(retry.attempts, 0);
        }
        // Native/transient failures retain their existing bounded retry policy.
        for attempt in 1..=MAX_ATTEMPTS {
            assert!(claim(&pool, "u", &job.id).await.unwrap());
            assert!(fail(&pool, "u", &job.id, "helper_failed").await.unwrap());
            let state = status(&pool, "u", "m").await.unwrap().unwrap();
            assert_eq!(state.attempts, attempt);
            assert_eq!(
                state.status,
                if attempt < MAX_ATTEMPTS {
                    "pending"
                } else {
                    "failed"
                }
            );
        }
    }

    #[tokio::test]
    async fn ownership_stale_input_and_cancellation_prevent_publication() {
        let pool = fixture().await;
        let job = queue(&pool, false).await;
        assert!(load_input(&pool, "other", "m").await.is_err());
        assert!(status(&pool, "other", "m").await.is_err());
        assert!(!claim(&pool, "other", &job.id).await.unwrap());
        assert!(get_result(&pool, "other", "m").await.is_err());
        claim(&pool, "u", &job.id).await.unwrap();
        let data = result(&pool, &job).await;
        assert!(publish(
            &pool,
            "u",
            &job,
            &data,
            "test",
            "test",
            10.,
            "changed audio"
        )
        .await
        .is_err());
        cancel(&pool, "u", "m").await.unwrap();
        assert!(
            publish(&pool, "u", &job, &data, "test", "test", 10., "audio")
                .await
                .is_err()
        );
        let retry = queue(&pool, false).await;
        complete(&pool, &retry).await;
        sqlx::query("UPDATE transcripts SET transcript='edited words' WHERE id='t'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(get_result(&pool, "u", "m").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn superseded_generation_and_deleted_meeting_cannot_publish() {
        let pool = fixture().await;
        let first = queue(&pool, false).await;
        claim(&pool, "u", &first.id).await.unwrap();
        let data = result(&pool, &first).await;
        let second = queue(&pool, true).await;
        assert!(
            publish(&pool, "u", &first, &data, "test", "test", 10., "audio")
                .await
                .is_err()
        );
        complete(&pool, &second).await;
        sqlx::query("DELETE FROM meetings WHERE id='m'")
            .execute(&pool)
            .await
            .unwrap();
        for table in [
            "diarization_jobs",
            "diarization_results",
            "diarization_speakers",
            "diarization_turns",
            "transcript_speaker_assignments",
        ] {
            let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
        assert!(
            publish(&pool, "u", &second, &data, "test", "test", 10., "audio")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn late_worker_cancellation_does_not_cancel_an_explicit_retry() {
        let pool = fixture().await;
        let first = queue(&pool, false).await;
        claim(&pool, "u", &first.id).await.unwrap();
        cancel(&pool, "u", "m").await.unwrap();
        let retry = queue(&pool, false).await;
        assert_eq!(retry.id, first.id);
        assert!(!cancel_job(&pool, "u", &first.id).await.unwrap());
        assert_eq!(
            status(&pool, "u", "m").await.unwrap().unwrap().status,
            "pending"
        );
        let next = queue(&pool, true).await;
        claim(&pool, "u", &next.id).await.unwrap();
        assert!(!cancel_job(&pool, "u", &first.id).await.unwrap());
        assert_eq!(
            status(&pool, "u", "m").await.unwrap().unwrap().status,
            "processing"
        );
    }

    #[test]
    fn fingerprint_covers_identity_text_source_timing_and_order() {
        let row = TranscriptInput {
            id: "t".into(),
            text: "words".into(),
            source_type: Some("user".into()),
            start: Some(0.),
            end: Some(1.),
        };
        let expected = transcript_fingerprint(&[row.clone()]);
        for index in 0..5 {
            let mut changed = row.clone();
            match index {
                0 => changed.id = "new".into(),
                1 => changed.text = "new".into(),
                2 => changed.source_type = None,
                3 => changed.start = None,
                _ => changed.end = Some(2.),
            };
            assert_ne!(expected, transcript_fingerprint(&[changed]));
        }
        let mut other = row.clone();
        other.id = "other".into();
        assert_ne!(
            transcript_fingerprint(&[row.clone(), other.clone()]),
            transcript_fingerprint(&[other, row])
        );
    }
}
