//! Integration tests for 1-on-1 opt-in Table Voice Chat WebRTC signaling & ICE config endpoint.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::too_many_lines
)]

use std::sync::Arc;
use std::time::Duration;

use boomer_protocol::{
    BotLevelDto, ClientMessage, ErrorCode, PROTOCOL_VERSION, ServerMessage, TableRoleDto,
    TableSettingsDto, TableSnapshotDto, VoiceSignalKindDto,
};
use boomer_server::adapters::memory::{CaptureMailSender, MemoryRepos, TestGoogleVerifier};
use boomer_server::auth::TokenSigner;
use boomer_server::{AppState, ServerConfig, build_router};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMsg;

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn spawn_voice_server() -> (String, String) {
    let repos = Arc::new(MemoryRepos::new());
    let mailer = Arc::new(CaptureMailSender::default());
    let google = Arc::new(TestGoogleVerifier);
    let signer = Arc::new(TokenSigner::new(b"voice-integration-test-secret-32!"));
    let state = AppState::new(
        ServerConfig::default(),
        signer,
        repos.clone(),
        repos.clone(),
        repos.clone(),
        repos.clone(),
        repos,
        mailer,
        google,
    );
    let router = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), format!("ws://{addr}/ws"))
}

async fn send_msg(ws: &mut WsStream, msg: &ClientMessage) {
    let text = serde_json::to_string(msg).unwrap();
    ws.send(WsMsg::Text(text.into())).await.unwrap();
}

async fn recv_until<F, T>(ws: &mut WsStream, mut pred: F) -> T
where
    F: FnMut(ServerMessage) -> Option<T>,
{
    let deadline = tokio::time::sleep(Duration::from_secs(3));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            () = &mut deadline => panic!("timed out waiting for expected ServerMessage"),
            frame = ws.next() => {
                let frame = frame.expect("socket closed unexpectedly").unwrap();
                if let WsMsg::Text(text) = frame {
                    let parsed: ServerMessage = serde_json::from_str(&text).unwrap();
                    if let Some(found) = pred(parsed) {
                        return found;
                    }
                }
            }
        }
    }
}

async fn connect_in_pool_room(ws_url: &str) -> (WsStream, String) {
    let (mut ws, _) = connect_async(ws_url).await.unwrap();
    send_msg(
        &mut ws,
        &ClientMessage::Hello {
            v: PROTOCOL_VERSION,
            session: None,
            guest: None,
        },
    )
    .await;
    let uid = recv_until(&mut ws, |m| match m {
        ServerMessage::Welcome { me: Some(me), .. } => Some(me.id),
        _ => None,
    })
    .await;
    send_msg(
        &mut ws,
        &ClientMessage::LobbyJoin {
            room: "pool-social-1".to_owned(),
        },
    )
    .await;
    recv_until(&mut ws, |m| {
        matches!(m, ServerMessage::LobbySnapshot(_)).then_some(())
    })
    .await;
    (ws, uid)
}

#[tokio::test]
async fn voice_ice_endpoint_returns_default_stun_servers() {
    let (base_http, _) = spawn_voice_server().await;
    let resp = reqwest::Client::new()
        .get(format!("{base_http}/api/voice/ice"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(json["relayOnly"], false);
    assert_ne!(json["iceServers"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn table_voice_chat_requires_both_seated_humans_and_relays_signals_privately() {
    let (_, ws_url) = spawn_voice_server().await;
    let (mut p1, p1_id) = connect_in_pool_room(&ws_url).await;
    let (mut p2, p2_id) = connect_in_pool_room(&ws_url).await;
    let (mut spec, _) = connect_in_pool_room(&ws_url).await;

    // Seat 1 creates table; Seat 2 joins as player; Spectator watches.
    send_msg(
        &mut p1,
        &ClientMessage::TableCreate(TableSettingsDto::default()),
    )
    .await;
    let table: TableSnapshotDto = *recv_until(&mut p1, |m| match m {
        ServerMessage::TableSnapshot(s) => Some(s),
        _ => None,
    })
    .await;
    assert_eq!(table.voice, [false, false]);

    send_msg(
        &mut p2,
        &ClientMessage::TableJoin {
            table_id: table.id.clone(),
            role: TableRoleDto::Player,
        },
    )
    .await;
    recv_until(&mut p2, |m| {
        matches!(m, ServerMessage::TableSnapshot(_)).then_some(())
    })
    .await;

    send_msg(
        &mut spec,
        &ClientMessage::TableJoin {
            table_id: table.id.clone(),
            role: TableRoleDto::Spectator,
        },
    )
    .await;
    recv_until(&mut spec, |m| {
        matches!(m, ServerMessage::TableSnapshot(_)).then_some(())
    })
    .await;

    // Spectator cannot toggle voice.
    send_msg(&mut spec, &ClientMessage::VoiceSet { enabled: true }).await;
    let spec_err = recv_until(&mut spec, |m| match m {
        ServerMessage::Error { code, re } if re == "voice.set" => Some(code),
        _ => None,
    })
    .await;
    assert_eq!(spec_err, ErrorCode::NotAllowed);

    // Seat 1 enables voice -> [true, false]. Signaling before Seat 2 opts in is rejected.
    send_msg(&mut p1, &ClientMessage::VoiceSet { enabled: true }).await;
    let st1 = recv_until(&mut p2, |m| match m {
        ServerMessage::VoiceState { seats } => Some(seats),
        _ => None,
    })
    .await;
    assert_eq!(st1, [true, false]);

    send_msg(
        &mut p1,
        &ClientMessage::VoiceSignal {
            kind: VoiceSignalKindDto::Offer,
            payload: "v=0\r\nfake-offer".to_owned(),
        },
    )
    .await;
    let premature_err = recv_until(&mut p1, |m| match m {
        ServerMessage::Error { code, re } if re == "voice.signal" => Some(code),
        _ => None,
    })
    .await;
    assert_eq!(premature_err, ErrorCode::NotAllowed);

    // Seat 2 opts in -> [true, true]. Now SDP Offer relays to Seat 2 and Answer relays to Seat 1.
    send_msg(&mut p2, &ClientMessage::VoiceSet { enabled: true }).await;
    let st2 = recv_until(&mut p1, |m| match m {
        ServerMessage::VoiceState { seats } if seats == [true, true] => Some(seats),
        _ => None,
    })
    .await;
    assert_eq!(st2, [true, true]);

    send_msg(
        &mut p1,
        &ClientMessage::VoiceSignal {
            kind: VoiceSignalKindDto::Offer,
            payload: "v=0\r\nreal-offer".to_owned(),
        },
    )
    .await;
    let offer = recv_until(&mut p2, |m| match m {
        ServerMessage::VoiceSignal {
            from,
            kind: VoiceSignalKindDto::Offer,
            payload,
        } => Some((from, payload)),
        _ => None,
    })
    .await;
    assert_eq!(offer, (p1_id, "v=0\r\nreal-offer".to_owned()));

    send_msg(
        &mut p2,
        &ClientMessage::VoiceSignal {
            kind: VoiceSignalKindDto::Answer,
            payload: "v=0\r\nreal-answer".to_owned(),
        },
    )
    .await;
    let answer = recv_until(&mut p1, |m| match m {
        ServerMessage::VoiceSignal {
            from,
            kind: VoiceSignalKindDto::Answer,
            payload,
        } => Some((from, payload)),
        _ => None,
    })
    .await;
    assert_eq!(answer, (p2_id, "v=0\r\nreal-answer".to_owned()));

    // Seat 2 leaves table -> Seat 1 immediately receives VoiceState [true, false].
    send_msg(&mut p2, &ClientMessage::TableLeave {}).await;
    let after_leave = recv_until(&mut p1, |m| match m {
        ServerMessage::VoiceState { seats } if seats == [true, false] => Some(seats),
        _ => None,
    })
    .await;
    assert_eq!(after_leave, [true, false]);

    // Adding a bot prevents enabling voice chat.
    send_msg(&mut p1, &ClientMessage::VoiceSet { enabled: false }).await;
    send_msg(
        &mut p1,
        &ClientMessage::BotAdd {
            level: BotLevelDto::Easy,
        },
    )
    .await;
    recv_until(&mut p1, |m| {
        matches!(m, ServerMessage::TableUpdate(_)).then_some(())
    })
    .await;
    send_msg(&mut p1, &ClientMessage::VoiceSet { enabled: true }).await;
    let bot_err = recv_until(&mut p1, |m| match m {
        ServerMessage::Error { code, re } if re == "voice.set" => Some(code),
        _ => None,
    })
    .await;
    assert_eq!(bot_err, ErrorCode::NotAllowed);
}
