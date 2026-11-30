//! `oshi chat`: talk to her from the terminal as the owner.

use futures::StreamExt;
use oshi_core::event::{EngineEvent, EventEnvelope};
use oshi_core::message::{ExternalChat, ExternalUser, InboundMessage, Receipt, ReceiptStatus};
use oshi_core::platform::{ChatKind, Platform};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::client::Api;
use crate::init::TERMINAL_OWNER;

pub async fn run(api: &Api) -> anyhow::Result<()> {
    let status: Value = api.get("/v1/status").await?;
    let name = status["character"].as_str().unwrap_or("Oshi").to_string();
    println!(
        "{name} · {} · {}",
        status["doing"].as_str().unwrap_or(""),
        status["mood"].as_str().unwrap_or("")
    );
    println!("{}", oshi_i18n::t("cli-chat-hint"));

    let mut req = api.ws_url("/v1/events").into_client_request()?;
    req.headers_mut()
        .insert("Authorization", format!("Bearer {}", api.token).parse()?);
    let (ws, _) = tokio_tungstenite::connect_async(req).await?;
    let (_tx, mut rx) = ws.split();

    let printer_name = name.clone();
    let printer = tokio::spawn(async move {
        while let Some(Ok(msg)) = rx.next().await {
            let Message::Text(t) = msg else { continue };
            let Ok(env) = serde_json::from_str::<EventEnvelope>(t.as_str()) else {
                continue;
            };
            match env.event {
                EngineEvent::MessageOutbound { message, .. }
                    if message.platform.as_str() == Platform::TERMINAL =>
                {
                    let wait = message.typing_ms.min(2500);
                    tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                    println!(
                        "\r{}",
                        oshi_i18n::ta(
                            "cli-chat-says",
                            &[("name", &printer_name), ("text", &message.text)]
                        )
                    );
                }
                EngineEvent::Typing {
                    platform,
                    active: true,
                    ..
                } if platform.as_str() == Platform::TERMINAL => {
                    eprint!(
                        "\r{}",
                        oshi_i18n::ta("cli-chat-typing", &[("name", &printer_name)])
                    );
                }
                _ => {}
            }
        }
    });

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if text == "/quit" || text == "/exit" {
            break;
        }
        let msg = InboundMessage {
            platform: Platform::new(Platform::TERMINAL),
            chat: ExternalChat {
                id: TERMINAL_OWNER.into(),
                kind: ChatKind::Private,
                title: None,
            },
            sender: ExternalUser {
                id: TERMINAL_OWNER.into(),
                display_name: None,
                username: None,
            },
            text: text.to_string(),
            attachments: Vec::new(),
            external_id: None,
            reply_to_external_id: None,
            sent_at: None,
            addressed: true,
        };
        let receipt: Receipt = api.post("/v1/messages", &msg).await?;
        if receipt.status != ReceiptStatus::Accepted
            && let Some(n) = receipt.notice
        {
            println!("({n})");
        }
    }
    printer.abort();
    Ok(())
}
