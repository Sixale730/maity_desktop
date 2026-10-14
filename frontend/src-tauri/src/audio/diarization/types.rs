use serde::{Deserialize, Serialize};

pub const ALIGNMENT_VERSION: &str = "temporal-union-v1";
pub const MAX_ATTEMPTS: i64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Microphone,
    System,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Microphone => "microphone",
            Self::System => "system",
        }
    }
    pub fn source_type(self) -> &'static str {
        match self {
            Self::Microphone => "user",
            Self::System => "interlocutor",
        }
    }
    pub fn from_source(value: Option<&str>) -> Option<Self> {
        match value {
            Some("user") => Some(Self::Microphone),
            Some("interlocutor") => Some(Self::System),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawTurn {
    pub start: f64,
    pub end: f64,
    pub speaker: i32,
}
#[derive(Debug, Clone)]
pub struct ChannelTurns {
    pub channel: Channel,
    pub duration: f64,
    pub turns: Vec<RawTurn>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TranscriptInput {
    pub id: String,
    pub text: String,
    pub source_type: Option<String>,
    pub start: Option<f64>,
    pub end: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Speaker {
    pub id: String,
    pub channel: Channel,
    pub display_order: i64,
    pub display_name: Option<String>,
}
impl Speaker {
    pub fn label(&self) -> String {
        self.display_name
            .clone()
            .unwrap_or_else(|| format!("Speaker {}", self.display_order))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Turn {
    pub speaker_id: String,
    pub channel: Channel,
    pub start: f64,
    pub end: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assignment {
    pub transcript_id: String,
    pub assignment: String,
    pub speaker_id: Option<String>,
    pub coverage: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Enrichment {
    pub speakers: Vec<Speaker>,
    pub turns: Vec<Turn>,
    pub assignments: Vec<Assignment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Job {
    pub id: String,
    pub user_id: String,
    pub meeting_id: String,
    pub generation: i64,
    /// Canonical selection: microphone, system, or both.
    pub channels: String,
    pub audio_fingerprint: String,
    pub transcript_fingerprint: String,
    pub config_fingerprint: String,
    pub status: String,
    pub attempts: i64,
    pub error_code: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiarizationResult {
    pub id: String,
    pub meeting_id: String,
    pub generation: i64,
    pub transcript_fingerprint: String,
    pub audio_fingerprint: String,
    pub config_fingerprint: String,
    pub engine_version: String,
    pub model_version: String,
    pub alignment_version: String,
    pub duration: f64,
    pub completed_at: String,
    pub transcripts: Vec<TranscriptInput>,
    #[serde(flatten)]
    pub enrichment: Enrichment,
}

#[derive(Debug, Clone)]
pub struct MeetingInput {
    pub folder_path: Option<String>,
    pub transcripts: Vec<TranscriptInput>,
    pub transcript_fingerprint: String,
}

pub struct EnqueueRequest<'a> {
    pub user_id: &'a str,
    pub meeting_id: &'a str,
    pub channels: &'a str,
    pub audio_fingerprint: &'a str,
    pub transcript_fingerprint: &'a str,
    pub config_fingerprint: &'a str,
    pub reprocess: bool,
}
