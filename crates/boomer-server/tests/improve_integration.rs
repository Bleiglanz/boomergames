//! Integration tests for `/improve` feedback & ideas chat, Claude participation,
//! timestamped persistence, and `/antonadmin` moderation & overview visibility.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::sync::Arc;
use std::time::Duration;

use boomer_server::adapters::memory::{CaptureMailSender, MemoryRepos, TestGoogleVerifier};
use boomer_server::auth::{ADMIN_EMAIL, TokenSigner};
use boomer_server::ports::{AiChatContext, AiFriend, BoxFuture, PortError};
use boomer_server::{AppState, ServerConfig, build_router};
use tokio::net::TcpListener;

struct StubClaudeAi;

impl AiFriend for StubClaudeAi {
    fn is_configured(&self) -> bool {
        true
    }

    fn generate_reply(&self, ctx: AiChatContext) -> BoxFuture<'_, Result<String, PortError>> {
        let last_text = ctx
            .recent_messages
            .last()
            .map_or_else(String::new, |m| m.text.clone());
        Box::pin(async move {
            Ok(format!(
                "Thanks for the idea! Anton will see \"{last_text}\" in the admin list."
            ))
        })
    }
}

async fn spawn_improve_server() -> (String, Arc<TokenSigner>, Arc<MemoryRepos>, AppState) {
    let repos = Arc::new(MemoryRepos::new());
    let mailer = Arc::new(CaptureMailSender::default());
    let google = Arc::new(TestGoogleVerifier);
    let signer = Arc::new(TokenSigner::new(b"improve-integration-test-secret!"));
    let state = AppState::new(
        ServerConfig::default(),
        Arc::clone(&signer),
        repos.clone(),
        repos.clone(),
        repos.clone(),
        repos.clone(),
        repos.clone(),
        mailer,
        google,
    )
    .with_admin_repo(Arc::clone(&repos) as Arc<dyn boomer_server::ports::AdminRepo>)
    .with_ai_friend(Arc::new(StubClaudeAi));

    let router = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), signer, repos, state)
}

#[tokio::test]
async fn improve_chat_persists_user_and_claude_replies_and_exposes_to_admin() {
    let (base, signer, _, _) = spawn_improve_server().await;
    let client = reqwest::Client::new();

    // 1. Initially empty, Claude available.
    let initial: serde_json::Value = client
        .get(format!("{base}/api/improve/messages"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial["aiAvailable"], true);
    assert_eq!(initial["messages"].as_array().unwrap().len(), 0);

    // 2. Post a user feedback message.
    let post_resp = client
        .post(format!("{base}/api/improve/messages"))
        .json(&serde_json::json!({
            "name": "Maria",
            "message": "Please add Backgammon and a dark wooden table!"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(post_resp.status(), reqwest::StatusCode::CREATED);
    let post_body: serde_json::Value = post_resp.json().await.unwrap();
    assert_eq!(post_body["aiPending"], true);
    assert_eq!(post_body["message"]["authorName"], "Maria");
    assert_eq!(post_body["message"]["isAi"], false);
    assert!(post_body["message"]["createdAt"].as_str().is_some());
    let user_msg_id = post_body["message"]["id"].as_i64().unwrap();

    // 3. Wait briefly for background Claude reply to persist.
    let mut messages = Vec::new();
    for _ in 0..20 {
        let list: serde_json::Value = client
            .get(format!("{base}/api/improve/messages"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let arr = list["messages"].as_array().unwrap().clone();
        if arr.len() >= 2 {
            messages = arr;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["authorName"], "Maria");
    assert_eq!(messages[1]["authorName"], "Claude (AI)");
    assert_eq!(messages[1]["isAi"], true);
    assert!(
        messages[1]["message"]
            .as_str()
            .unwrap()
            .contains("Backgammon")
    );

    // 4. Admin overview exposes both persisted rows with timestamps and counts user messages.
    let admin_token = signer
        .sign_admin_google(ADMIN_EMAIL, "google-sub-admin")
        .unwrap();
    let overview: serde_json::Value = client
        .get(format!("{base}/antonadmin/api/overview"))
        .bearer_auth(&admin_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(overview["server"]["improveUserMessages"], 1);
    assert_eq!(overview["improveMessages"].as_array().unwrap().len(), 2);

    // 5. Non-admin cannot delete; admin can delete.
    let unauth_del = client
        .post(format!("{base}/antonadmin/api/improve/delete"))
        .json(&serde_json::json!({ "messageId": user_msg_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_del.status(), reqwest::StatusCode::FORBIDDEN);

    let ok_del = client
        .post(format!("{base}/antonadmin/api/improve/delete"))
        .bearer_auth(&admin_token)
        .json(&serde_json::json!({ "messageId": user_msg_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_del.status(), reqwest::StatusCode::OK);

    let after_del: serde_json::Value = client
        .get(format!("{base}/api/improve/messages"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_del["messages"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn improve_chat_enforces_rate_limit_auth_identity_mute_and_maintenance() {
    use boomer_server::ports::UserRepo;
    use chrono::{Duration as ChronoDuration, Utc};

    let (base, signer, repos, state) = spawn_improve_server().await;
    let client = reqwest::Client::new();

    // 1. Per-author 2s rate limit blocks immediate duplicate guest post (429).
    let first = client
        .post(format!("{base}/api/improve/messages"))
        .json(&serde_json::json!({ "name": "Spammer", "message": "First idea" }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), reqwest::StatusCode::CREATED);

    let second = client
        .post(format!("{base}/api/improve/messages"))
        .json(&serde_json::json!({ "name": "Spammer", "message": "Instant second post" }))
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), reqwest::StatusCode::TOO_MANY_REQUESTS);

    // 2. Signed-in user via Bearer token posts with verified display_name (ignoring spoofed guest name).
    let (user, _) = repos
        .find_or_create_by_email("alice@example.com", None, Some("AliceReal"))
        .await
        .unwrap();
    let sess_tok = signer.sign_session(user.id, user.session_version).unwrap();

    let authed_post = client
        .post(format!("{base}/api/improve/messages"))
        .bearer_auth(&sess_tok)
        .json(&serde_json::json!({ "name": "SpoofedName", "message": "Love the 3D chess board!" }))
        .send()
        .await
        .unwrap();
    assert_eq!(authed_post.status(), reqwest::StatusCode::CREATED);
    let authed_body: serde_json::Value = authed_post.json().await.unwrap();
    assert_eq!(authed_body["message"]["authorName"], "AliceReal");

    // 3. Muted registered user is rejected with 403 Forbidden.
    repos
        .set_mute(user.id, Some(Utc::now() + ChronoDuration::hours(1)))
        .await
        .unwrap();
    let muted_post = client
        .post(format!("{base}/api/improve/messages"))
        .bearer_auth(&sess_tok)
        .json(&serde_json::json!({ "message": "Should be blocked" }))
        .send()
        .await
        .unwrap();
    assert_eq!(muted_post.status(), reqwest::StatusCode::FORBIDDEN);

    // 4. Maintenance mode returns 503 Service Unavailable on both GET and POST.
    state.set_maintenance(true, Some("Scheduled upgrade"));
    let maint_get = client
        .get(format!("{base}/api/improve/messages"))
        .send()
        .await
        .unwrap();
    assert_eq!(maint_get.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);

    let maint_post = client
        .post(format!("{base}/api/improve/messages"))
        .json(&serde_json::json!({ "name": "Guest", "message": "Hi" }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        maint_post.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
}
