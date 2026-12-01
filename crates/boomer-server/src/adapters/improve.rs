//! Public `/improve` feedback & ideas chat API with PostgreSQL persistence and Claude participation.
//!
//! - Zero HTTP cookies: signed-in users optionally authenticate via `Authorization: Bearer <session>`.
//! - Every human message and Claude reply is stored in `improve_messages` with a UTC timestamp.
//! - Rate-limited per author to prevent accidental double-posts or spam, while Claude replies
//!   asynchronously using the shared [`crate::ports::AiFriend`] safety budget.

use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use axum::response::IntoResponse;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::ports::{
    AiChatContext, AiChatTurn, ImproveMessageRecord, NewActivityEvent, NewImproveMessage, PortError,
};
use crate::state::AppState;

/// Maximum number of recent `/improve` messages returned to the public chat page.
const PUBLIC_HISTORY_LIMIT: usize = 200;

/// Maximum characters allowed in a single `/improve` feedback message.
const MAX_MESSAGE_CHARS: usize = 800;

/// Maximum characters allowed in a guest nickname on `/improve`.
const MAX_NAME_CHARS: usize = 24;

/// Minimum delay between consecutive posts from the same author label.
const AUTHOR_POST_COOLDOWN: Duration = Duration::from_secs(2);

/// Minimum delay between automatic Claude replies on `/improve` to protect API budget.
const AI_REPLY_COOLDOWN: Duration = Duration::from_secs(4);

/// Maximum recent messages supplied as conversation context to Claude.
const AI_CONTEXT_WINDOW: usize = 10;

/// Display name used for persisted Claude replies in `improve_messages`.
pub const IMPROVE_AI_AUTHOR: &str = "Claude (AI)";

/// Wire DTO for a single persisted `/improve` chat message.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproveMessageDto {
    /// Database primary key.
    pub id: i64,
    /// Author display name.
    pub author_name: String,
    /// Whether authored by Claude AI.
    pub is_ai: bool,
    /// Message text.
    pub message: String,
    /// UTC creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Response payload for `GET /api/improve/messages`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproveListResponse {
    /// Whether Claude AI is configured and actively participating.
    pub ai_available: bool,
    /// Chronological list (oldest → newest) of persisted messages.
    pub messages: Vec<ImproveMessageDto>,
}

/// Request payload for `POST /api/improve/messages`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImprovePostRequest {
    /// Optional nickname for guests (ignored when signed in with a valid session token).
    #[serde(default)]
    pub name: Option<String>,
    /// Feedback, bug report, game suggestion, or site improvement message.
    pub message: String,
}

/// Response payload for `POST /api/improve/messages`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImprovePostResponse {
    /// Persisted message record.
    pub message: ImproveMessageDto,
    /// Whether Claude was triggered to post a reply shortly.
    pub ai_pending: bool,
}

impl From<ImproveMessageRecord> for ImproveMessageDto {
    fn from(r: ImproveMessageRecord) -> Self {
        Self {
            id: r.id,
            author_name: r.author_name,
            is_ai: r.is_ai,
            message: r.message,
            created_at: r.created_at,
        }
    }
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(AUTHORIZATION)?.to_str().ok()?.trim();
    raw.strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|tok| !tok.is_empty())
}

fn sanitize_single_line(raw: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(max_chars).collect())
}

fn sanitize_message(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect();
    let normalized = cleaned
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if normalized.is_empty() {
        return None;
    }
    Some(normalized.chars().take(MAX_MESSAGE_CHARS).collect())
}

/// `GET /api/improve/messages` — returns recent persisted `/improve` feedback chat messages.
pub async fn improve_list_handler(State(state): State<AppState>) -> impl IntoResponse {
    if state.is_maintenance() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "maintenance" })),
        )
            .into_response();
    }

    match state
        .admin
        .list_improve_messages(PUBLIC_HISTORY_LIMIT)
        .await
    {
        Ok(mut rows) => {
            rows.reverse();
            let messages = rows.into_iter().map(ImproveMessageDto::from).collect();
            (
                StatusCode::OK,
                Json(ImproveListResponse {
                    ai_available: state.ai_friend.is_configured(),
                    messages,
                }),
            )
                .into_response()
        }
        Err(err) => {
            warn!(%err, "failed to load /improve chat history");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({ "error": "database_unavailable" })),
            )
                .into_response()
        }
    }
}

/// `POST /api/improve/messages` — persists a user feedback message and triggers Claude to participate.
pub async fn improve_post_handler(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<ImprovePostRequest>,
) -> impl IntoResponse {
    if state.is_maintenance() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "maintenance" })),
        )
            .into_response();
    }

    let Some(message) = sanitize_message(&req.message) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "message_empty" })),
        )
            .into_response();
    };

    // Resolve signed-in user identity if an optional Bearer session token was supplied.
    let (author_user_id, author_name) =
        match resolve_author(&headers, &state, req.name.as_deref()).await {
            Ok(pair) => pair,
            Err((code, err_key)) => {
                return (code, Json(serde_json::json!({ "error": err_key }))).into_response();
            }
        };

    // Per-author spam cooldown.
    {
        let mut guard = state.improve_guard.lock().await;
        let now = Instant::now();
        let rate_key = author_user_id.map_or_else(
            || format!("guest:{}", author_name.to_ascii_lowercase()),
            |uid| format!("u:{uid}"),
        );
        if let Some(&last) = guard.last_post_by_author.get(&rate_key)
            && now.duration_since(last) < AUTHOR_POST_COOLDOWN
        {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(serde_json::json!({ "error": "rate_limited" })),
            )
                .into_response();
        }
        if guard.last_post_by_author.len() > 2_048 {
            guard
                .last_post_by_author
                .retain(|_, ts| now.duration_since(*ts) < Duration::from_secs(60));
        }
        guard.last_post_by_author.insert(rate_key, now);
    }

    let saved = match state
        .admin
        .insert_improve_message(NewImproveMessage {
            author_user_id,
            author_name: author_name.clone(),
            is_ai: false,
            message: message.clone(),
        })
        .await
    {
        Ok(rec) => rec,
        Err(err) => {
            warn!(%err, "failed to persist /improve message");
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({ "error": "database_unavailable" })),
            )
                .into_response();
        }
    };

    let preview: String = message.chars().take(120).collect();
    state.record_activity_async(NewActivityEvent {
        event_type: "improve_post".to_owned(),
        actor_user_id: author_user_id,
        actor_label: author_name,
        auth_provider: None,
        game: None,
        details: Some(preview),
    });

    let ai_pending = maybe_spawn_claude_reply(&state).await;

    (
        StatusCode::CREATED,
        Json(ImprovePostResponse {
            message: ImproveMessageDto::from(saved),
            ai_pending,
        }),
    )
        .into_response()
}

async fn resolve_author(
    headers: &HeaderMap,
    state: &AppState,
    raw_name: Option<&str>,
) -> Result<(Option<i64>, String), (StatusCode, &'static str)> {
    if let Some(token) = extract_bearer(headers)
        && let Ok(claims) = state.signer.verify_session(token)
        && let Ok(Some(user)) = state.users.find_by_id(claims.user_id).await
        && user.session_version == claims.session_version
    {
        let now = Utc::now();
        if user.banned_until.is_some_and(|until| until > now) {
            return Err((StatusCode::FORBIDDEN, "banned"));
        }
        if user.muted_until.is_some_and(|until| until > now) {
            return Err((StatusCode::FORBIDDEN, "muted"));
        }
        return Ok((Some(user.id), user.display_name));
    }

    let guest_name = raw_name
        .and_then(|n| sanitize_single_line(n, MAX_NAME_CHARS))
        .filter(|n| !n.eq_ignore_ascii_case("claude") && !n.eq_ignore_ascii_case(IMPROVE_AI_AUTHOR))
        .unwrap_or_else(|| "Guest".to_owned());

    Ok((None, guest_name))
}

async fn maybe_spawn_claude_reply(state: &AppState) -> bool {
    if !state.ai_friend.is_configured() {
        return false;
    }
    {
        let mut guard = state.improve_guard.lock().await;
        if guard.ai_in_flight {
            return false;
        }
        if let Some(last) = guard.last_ai_reply_at
            && last.elapsed() < AI_REPLY_COOLDOWN
        {
            return false;
        }
        guard.ai_in_flight = true;
    }

    let state_clone = state.clone();
    tokio::spawn(async move {
        run_claude_improve_reply(&state_clone).await;
    });
    true
}

async fn run_claude_improve_reply(state: &AppState) {
    let history = state
        .admin
        .list_improve_messages(AI_CONTEXT_WINDOW)
        .await
        .unwrap_or_default();

    let recent_messages: Vec<AiChatTurn> = history
        .into_iter()
        .rev()
        .map(|row| AiChatTurn {
            speaker: row.author_name,
            text: row.message,
            is_ai: row.is_ai,
        })
        .collect();

    let ctx = AiChatContext {
        setting: "Boomergames /improve feedback & ideas chat — visitors and players share bug reports, \
                  improvement suggestions, new game wishes, or general ideas for Anton (the creator). \
                  Respond warmly in the user's language, acknowledge their bug/idea constructively, ask one \
                  helpful clarifying question if appropriate, and reassure them that Anton reviews every \
                  saved entry in the admin console."
            .to_owned(),
        recent_messages,
    };

    let result = state.ai_friend.generate_reply(ctx).await;

    match result {
        Ok(raw_reply) => {
            if let Some(clean) = sanitize_message(&raw_reply) {
                let _ = state
                    .admin
                    .insert_improve_message(NewImproveMessage {
                        author_user_id: None,
                        author_name: IMPROVE_AI_AUTHOR.to_owned(),
                        is_ai: true,
                        message: clean,
                    })
                    .await;
            }
        }
        Err(PortError::Conflict(_)) => {
            warn!("Claude /improve reply skipped: AI call budget reached");
        }
        Err(err) => {
            warn!(%err, "Claude /improve reply failed");
        }
    }

    let mut guard = state.improve_guard.lock().await;
    guard.ai_in_flight = false;
    guard.last_ai_reply_at = Some(Instant::now());
}
