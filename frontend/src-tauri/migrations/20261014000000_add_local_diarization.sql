-- Additive local enrichment; legacy transcript/source columns remain authoritative.
CREATE TABLE diarization_jobs (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL CHECK(generation > 0),
    channels TEXT NOT NULL CHECK(channels IN ('microphone','system','both')),
    audio_fingerprint TEXT NOT NULL,
    transcript_fingerprint TEXT NOT NULL,
    config_fingerprint TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('pending','processing','done','failed','cancelled','skipped')),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts BETWEEN 0 AND 3),
    error_code TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE(meeting_id,generation)
);
CREATE INDEX idx_diarization_pending ON diarization_jobs(user_id,status,created_at);
CREATE UNIQUE INDEX idx_diarization_one_live_job ON diarization_jobs(meeting_id) WHERE status IN ('pending','processing');

CREATE TABLE diarization_results (
    id TEXT PRIMARY KEY REFERENCES diarization_jobs(id) ON DELETE CASCADE,
    meeting_id TEXT NOT NULL UNIQUE REFERENCES meetings(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    transcript_fingerprint TEXT NOT NULL,
    audio_fingerprint TEXT NOT NULL,
    config_fingerprint TEXT NOT NULL,
    engine_version TEXT NOT NULL,
    model_version TEXT NOT NULL,
    alignment_version TEXT NOT NULL,
    duration REAL NOT NULL CHECK(duration > 0),
    completed_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE diarization_speakers (
    result_id TEXT NOT NULL REFERENCES diarization_results(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    channel TEXT NOT NULL CHECK(channel IN ('microphone','system')),
    display_order INTEGER NOT NULL CHECK(display_order > 0),
    display_name TEXT,
    PRIMARY KEY(result_id,id),
    UNIQUE(result_id,display_order)
);
CREATE TABLE diarization_turns (
    result_id TEXT NOT NULL REFERENCES diarization_results(id) ON DELETE CASCADE,
    speaker_id TEXT NOT NULL,
    start REAL NOT NULL CHECK(start >= 0),
    end REAL NOT NULL CHECK(end > start),
    FOREIGN KEY(result_id,speaker_id) REFERENCES diarization_speakers(result_id,id) ON DELETE CASCADE
);
CREATE INDEX idx_diarization_turn_time ON diarization_turns(result_id,start,end);
CREATE TABLE transcript_speaker_assignments (
    result_id TEXT NOT NULL REFERENCES diarization_results(id) ON DELETE CASCADE,
    transcript_id TEXT NOT NULL REFERENCES transcripts(id) ON DELETE CASCADE,
    assignment TEXT NOT NULL CHECK(assignment IN ('assigned','mixed','unknown')),
    speaker_id TEXT,
    coverage REAL NOT NULL CHECK(coverage BETWEEN 0 AND 1),
    PRIMARY KEY(result_id,transcript_id),
    FOREIGN KEY(result_id,speaker_id) REFERENCES diarization_speakers(result_id,id) ON DELETE CASCADE,
    CHECK((assignment = 'assigned' AND speaker_id IS NOT NULL) OR (assignment <> 'assigned' AND speaker_id IS NULL))
);
