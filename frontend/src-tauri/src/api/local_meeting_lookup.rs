//! Resolve a cloud conversation's idempotency key to its local recording.
//! Keys are only meaningful within the active account; ambiguous legacy data
//! must not select an arbitrary recording for playback or enrichment.
use sqlx::SqlitePool;

pub async fn resolve_local_meeting_id(
    pool: &SqlitePool,
    user_id: Option<&str>,
    idempotency_key: &str,
) -> Result<Option<String>, sqlx::Error> {
    let Some(user_id) = user_id.filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    if idempotency_key.trim().is_empty() {
        return Ok(None);
    }
    let mut matches: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM meetings WHERE user_id = ? AND cloud_idempotency_key = ? LIMIT 2",
    )
    .bind(user_id)
    .bind(idempotency_key)
    .fetch_all(pool)
    .await?;
    Ok(if matches.len() == 1 {
        matches.pop()
    } else {
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn resolves_only_exact_unambiguous_matches_owned_by_current_account() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(
            "CREATE TABLE meetings(id TEXT PRIMARY KEY,user_id TEXT,cloud_idempotency_key TEXT);
             INSERT INTO meetings VALUES
             ('mine','alice','shared-key'),
             ('theirs','bob','shared-key'),
             ('legacy',NULL,'legacy-key'),
             ('duplicate-a','alice','ambiguous-key'),
             ('duplicate-b','alice','ambiguous-key');",
        )
        .execute(&pool)
        .await
        .unwrap();

        for (user, key, expected) in [
            (Some("alice"), "shared-key", Some("mine")),
            (Some("bob"), "shared-key", Some("theirs")),
            (Some("other"), "shared-key", None),
            (None, "shared-key", None),
            (Some(""), "shared-key", None),
            (Some("alice"), "missing-key", None),
            (Some("alice"), "legacy-key", None),
            (Some("alice"), "ambiguous-key", None),
            (Some("alice"), " shared-key", None),
            (Some("alice"), "SHARED-KEY", None),
            (Some("alice"), "", None),
        ] {
            let actual = resolve_local_meeting_id(&pool, user, key).await.unwrap();
            assert_eq!(actual.as_deref(), expected, "user={user:?}, key={key:?}");
        }
    }
}
