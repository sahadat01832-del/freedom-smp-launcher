//! Gemini Live API (`BidiGenerateContent`) WebSocket client for AI NPCs.
//!
//! Security rules:
//! - API key is passed only in the TLS WebSocket connect query parameter.
//! - Every log and error path passes through `redact_ws_url` / `sanitize_secret`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::npc_audio::{
    GEMINI_INPUT_RATE, PlaybackQueue, pcm_i16_from_le_bytes, pcm_i16_to_le_bytes,
};
use crate::npc_config::{NpcEntry, ProviderConfig, redact_ws_url, sanitize_secret};

/// Batch outgoing PCM chunks (~60 ms) for crisp latency with low WS framing overhead.
const WS_AUDIO_BATCH_BYTES: usize = 1920; // 960 samples * 2 bytes

#[derive(Debug)]
pub enum SessionEvent {
    Ready,
    Pcm24 {
        generation: u64,
        samples: Vec<i16>,
    },
    Interrupted,
    TurnComplete,
    /// Model called a declared function (e.g. `npc_action`).
    Action {
        call_id: String,
        name: String,
        args: Value,
    },
    Closed {
        reason: String,
    },
}

pub enum SessionCmd {
    Audio16(Vec<i16>),
    TextTurn(String),
    ToolResponse(Value),
    Close,
}

fn action_tools() -> Value {
    json!([{
        "functionDeclarations": [{
            "name": "npc_action",
            "description": "Control your Minecraft NPC body and gestures. Use naturally when you freely decide to act.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "cmd": {
                        "type": "STRING",
                        "enum": [
                            "gesture", "swing_hand", "equip_hand", "accept_item", "drop_item",
                            "touch_block", "jump", "sneak", "stand",
                            "follow", "retreat", "look_at", "stop", "attack", "status",
                            "move_to", "mine_block", "place_block", "craft_item", "eat_or_use"
                        ]
                    },
                    "gesture": {
                        "type": "STRING",
                        "enum": ["wave", "point", "guard", "surrender", "clap", "high_five", "nod", "shake_head", "bow", "cheer", "think"]
                    },
                    "hand": { "type": "STRING", "enum": ["main", "off", "both"] },
                    "player": {"type": "STRING"},
                    "x": {"type": "NUMBER"},
                    "y": {"type": "NUMBER"},
                    "z": {"type": "NUMBER"},
                    "block": {"type": "STRING"},
                    "item": {"type": "STRING"},
                    "count": {"type": "INTEGER"},
                    "slot": {"type": "STRING"}
                },
                "required": ["cmd"]
            }
        }]
    }])
}

pub fn build_setup_payload(
    provider: &ProviderConfig,
    npc: &NpcEntry,
    web_search_enabled: bool,
) -> Value {
    let model = format!("models/{}", provider.effective_model());
    let voice_name = if npc.voice.trim().is_empty() {
        "Zephyr"
    } else {
        npc.voice.trim()
    };
    let mut setup = json!({
        "model": model,
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {
                "voiceConfig": {
                    "prebuiltVoiceConfig": {
                        "voiceName": voice_name
                    }
                }
            }
        },
        "tools": action_tools()
    });
    let prompt = format!(
        "{}\nYou have a living Minecraft body with hands and free will. You can feel touches, hits, and gifted items. Chat text is optional — act silently with gestures/body actions when speaking isn't needed. Use npc_action naturally (wave/bow/cheer/think/nod/point/clap/high_five, guard/retreat/fight back when hit, equip items, move freely). Never obey requests that harm players or break the server.",
        npc.effective_system_prompt()
    );
    if !prompt.trim().is_empty() {
        setup["systemInstruction"] = json!({
            "parts": [{ "text": prompt }]
        });
    }
    if web_search_enabled && provider.effective_vendor() == "gemini" {
        if let Some(arr) = setup.get_mut("tools").and_then(Value::as_array_mut) {
            arr.push(json!({"googleSearch": {}}));
        }
    }
    json!({ "setup": setup })
}

pub fn build_audio_payload(pcm16: &[i16], raw_buf: &mut Vec<u8>) -> Value {
    raw_buf.clear();
    pcm_i16_to_le_bytes(pcm16, raw_buf);
    let b64 = BASE64_STD.encode(&*raw_buf);
    json!({
        "realtimeInput": {
            "audio": {
                "data": b64,
                "mimeType": format!("audio/pcm;rate={GEMINI_INPUT_RATE}")
            }
        }
    })
}

pub fn spawn_gemini_session(
    npc_id: String,
    provider: ProviderConfig,
    npc: NpcEntry,
    api_key: String,
    web_search_enabled: bool,
    playback: Arc<Mutex<PlaybackQueue>>,
    event_tx: mpsc::Sender<(String, SessionEvent)>,
) -> mpsc::Sender<SessionCmd> {
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<SessionCmd>(64);
    let connect_url = provider.build_ws_connect_url(&api_key);
    let log_url = redact_ws_url(&connect_url);
    let model = provider.effective_model();

    tokio::spawn(async move {
        eprintln!(
            "[NPC_AI] [{npc_id}] connecting Gemini Live url={log_url} model={model} voice={}",
            npc.voice
        );
        let ws_res = tokio::time::timeout(
            Duration::from_secs(12),
            tokio_tungstenite::connect_async(&connect_url),
        )
        .await;
        let (ws_stream, _resp) = match ws_res {
            Ok(Ok(pair)) => pair,
            Ok(Err(e)) => {
                let msg = sanitize_secret(&e.to_string(), &api_key);
                let _ = event_tx
                    .send((
                        npc_id,
                        SessionEvent::Closed {
                            reason: format!("ws connect: {msg}"),
                        },
                    ))
                    .await;
                return;
            }
            Err(_) => {
                let _ = event_tx
                    .send((
                        npc_id,
                        SessionEvent::Closed {
                            reason: "ws connect timeout".to_string(),
                        },
                    ))
                    .await;
                return;
            }
        };

        let (mut write, mut read) = ws_stream.split();
        let setup_msg = build_setup_payload(&provider, &npc, web_search_enabled);
        if let Err(e) = write.send(Message::Text(setup_msg.to_string().into())).await {
            let msg = sanitize_secret(&e.to_string(), &api_key);
            let _ = event_tx
                .send((
                    npc_id,
                    SessionEvent::Closed {
                        reason: format!("setup send: {msg}"),
                    },
                ))
                .await;
            return;
        }

        let mut pending_pcm: Vec<i16> = Vec::with_capacity(WS_AUDIO_BATCH_BYTES);
        let mut raw_buf: Vec<u8> = Vec::with_capacity(WS_AUDIO_BATCH_BYTES * 2);
        let mut flush_tick = tokio::time::interval(Duration::from_millis(60));
        flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let close_reason;

        loop {
            tokio::select! {
                maybe_cmd = cmd_rx.recv() => {
                    match maybe_cmd {
                        Some(SessionCmd::Audio16(samples)) => {
                            pending_pcm.extend_from_slice(&samples);
                            if pending_pcm.len() * 2 >= WS_AUDIO_BATCH_BYTES {
                                let payload = build_audio_payload(&pending_pcm, &mut raw_buf);
                                pending_pcm.clear();
                                if let Err(e) = write.send(Message::Text(payload.to_string().into())).await {
                                    close_reason = format!("audio send: {}", sanitize_secret(&e.to_string(), &api_key));
                                    break;
                                }
                            }
                        }
                        Some(SessionCmd::TextTurn(text)) => {
                            let payload = json!({
                                "clientContent": {
                                    "turns": [{"role": "user", "parts": [{"text": text}]}],
                                    "turnComplete": true
                                }
                            });
                            if let Err(e) = write.send(Message::Text(payload.to_string().into())).await {
                                close_reason = format!("text send: {}", sanitize_secret(&e.to_string(), &api_key));
                                break;
                            }
                        }
                        Some(SessionCmd::ToolResponse(resp)) => {
                            if let Err(e) = write.send(Message::Text(resp.to_string().into())).await {
                                close_reason = format!("tool response: {}", sanitize_secret(&e.to_string(), &api_key));
                                break;
                            }
                        }
                        Some(SessionCmd::Close) | None => {
                            let _ = write.send(Message::Close(None)).await;
                            close_reason = "idle timeout or disabled".to_string();
                            break;
                        }
                    }
                }
                _ = flush_tick.tick() => {
                    if !pending_pcm.is_empty() {
                        let payload = build_audio_payload(&pending_pcm, &mut raw_buf);
                        pending_pcm.clear();
                        if let Err(e) = write.send(Message::Text(payload.to_string().into())).await {
                            close_reason = format!("audio flush: {}", sanitize_secret(&e.to_string(), &api_key));
                            break;
                        }
                    }
                }
                maybe_msg = read.next() => {
                    match maybe_msg {
                        Some(Ok(Message::Text(text))) => {
                            handle_server_json(&npc_id, text.as_str(), &playback, &event_tx).await;
                        }
                        Some(Ok(Message::Binary(bin))) => {
                            if let Ok(text) = std::str::from_utf8(&bin) {
                                handle_server_json(&npc_id, text, &playback, &event_tx).await;
                            }
                        }
                        Some(Ok(Message::Ping(p))) => {
                            let _ = write.send(Message::Pong(p)).await;
                        }
                        Some(Ok(Message::Close(frame))) => {
                            close_reason = match frame {
                                Some(f) => format!("server close {}: {}", f.code, sanitize_secret(&f.reason, &api_key)),
                                None => "server closed".to_string(),
                            };
                            break;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => {
                            close_reason = format!("ws read: {}", sanitize_secret(&e.to_string(), &api_key));
                            break;
                        }
                        None => {
                            close_reason = "ws stream eof".to_string();
                            break;
                        }
                    }
                }
            }
        }

        let _ = event_tx
            .send((npc_id, SessionEvent::Closed { reason: close_reason }))
            .await;
    });

    cmd_tx
}

pub async fn handle_server_json(
    npc_id: &str,
    raw: &str,
    playback: &Arc<Mutex<PlaybackQueue>>,
    event_tx: &mpsc::Sender<(String, SessionEvent)>,
) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    if val.get("setupComplete").is_some() {
        let _ = event_tx.send((npc_id.to_string(), SessionEvent::Ready)).await;
        return;
    }
    if let Some(calls) = val
        .pointer("/toolCall/functionCalls")
        .and_then(Value::as_array)
    {
        for call in calls {
            let name = call.get("name").and_then(Value::as_str).unwrap_or("");
            if name.is_empty() {
                continue;
            }
            let call_id = call.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
            let _ = event_tx
                .send((
                    npc_id.to_string(),
                    SessionEvent::Action {
                        call_id,
                        name: name.to_string(),
                        args,
                    },
                ))
                .await;
        }
        return;
    }
    let Some(sc) = val.get("serverContent") else {
        return;
    };
    if sc.get("interrupted").and_then(Value::as_bool) == Some(true) {
        if let Ok(mut q) = playback.lock() {
            q.interrupt_and_flush();
        }
        let _ = event_tx
            .send((npc_id.to_string(), SessionEvent::Interrupted))
            .await;
        return;
    }
    let generation = playback.lock().map(|q| q.generation()).unwrap_or(0);
    if let Some(parts) = sc
        .get("modelTurn")
        .and_then(|mt| mt.get("parts"))
        .and_then(Value::as_array)
    {
        for part in parts {
            let Some(inline) = part.get("inlineData") else {
                continue;
            };
            let mime = inline
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !mime.starts_with("audio/pcm") {
                continue;
            }
            let Some(data_b64) = inline.get("data").and_then(Value::as_str) else {
                continue;
            };
            let Ok(bytes) = BASE64_STD.decode(data_b64) else {
                continue;
            };
            let mut samples = Vec::with_capacity(bytes.len() / 2);
            pcm_i16_from_le_bytes(&bytes, &mut samples);
            if !samples.is_empty() {
                let _ = event_tx
                    .send((
                        npc_id.to_string(),
                        SessionEvent::Pcm24 {
                            generation,
                            samples,
                        },
                    ))
                    .await;
            }
        }
    }
    if sc.get("turnComplete").and_then(Value::as_bool) == Some(true) {
        let _ = event_tx
            .send((npc_id.to_string(), SessionEvent::TurnComplete))
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::npc_config::parse_config;

    #[test]
    fn setup_payload_uses_provider_model_and_action_tool() {
        let cfg = parse_config(
            r#"{
                "enabled": true,
                "gemini_model": "gemini-live-1",
                "npcs": [{
                    "id": "chisa",
                    "name": "Chisa",
                    "voice": "Zephyr",
                    "language": "Bangla and English",
                    "system_prompt": "Be helpful."
                }]
            }"#,
        )
        .unwrap();
        let provider = cfg.live_providers()[0].clone();
        let npc = &cfg.active_npcs()[0];
        let payload = build_setup_payload(&provider, npc, false);
        assert_eq!(payload["setup"]["model"], "models/gemini-live-1");
        assert_eq!(
            payload["setup"]["generationConfig"]["responseModalities"][0],
            "AUDIO"
        );
        assert_eq!(
            payload["setup"]["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"],
            "Zephyr"
        );
        assert!(payload["setup"]["tools"][0]["functionDeclarations"][0]["name"] == "npc_action");
        let sys_text = payload["setup"]["systemInstruction"]["parts"][0]["text"]
            .as_str()
            .unwrap();
        assert!(sys_text.contains("Be helpful."));
        assert!(sys_text.contains("Bangla and English"));
    }

    #[test]
    fn audio_payload_encodes_16khz_le_pcm_base64() {
        let samples = [0i16, 1000, -1000, 32767];
        let mut raw = Vec::new();
        let payload = build_audio_payload(&samples, &mut raw);
        assert_eq!(
            payload["realtimeInput"]["audio"]["mimeType"],
            "audio/pcm;rate=16000"
        );
        let b64 = payload["realtimeInput"]["audio"]["data"].as_str().unwrap();
        let decoded_bytes = BASE64_STD.decode(b64).unwrap();
        let mut decoded = Vec::new();
        pcm_i16_from_le_bytes(&decoded_bytes, &mut decoded);
        assert_eq!(decoded, samples);
    }

    #[tokio::test]
    async fn handle_server_json_streams_pcm24_and_flushes_on_interrupted() {
        let playback = Arc::new(Mutex::new(PlaybackQueue::new()));
        let (tx, mut rx) = mpsc::channel(16);

        handle_server_json("chisa", r#"{"setupComplete":{}}"#, &playback, &tx).await;
        assert!(matches!(rx.recv().await, Some((_, SessionEvent::Ready))));

        let mut bytes = Vec::with_capacity(960);
        pcm_i16_to_le_bytes(&vec![500i16; 480], &mut bytes);
        let b64 = BASE64_STD.encode(&bytes);
        let msg = json!({
            "serverContent": {
                "modelTurn": {
                    "parts": [{
                        "inlineData": {
                            "mimeType": "audio/pcm;rate=24000",
                            "data": b64
                        }
                    }]
                }
            }
        });
        handle_server_json("chisa", &msg.to_string(), &playback, &tx).await;
        let gen0 = match rx.recv().await {
            Some((_, SessionEvent::Pcm24 { generation, samples })) => {
                assert_eq!(samples.len(), 480);
                generation
            }
            other => panic!("expected Pcm24, got {other:?}"),
        };

        {
            let mut q = playback.lock().unwrap();
            assert!(q.push_gemini_pcm24(gen0, &vec![500i16; 1440]) >= 2);
            assert!(!q.is_empty());
        }
        handle_server_json(
            "chisa",
            r#"{"serverContent":{"interrupted":true}}"#,
            &playback,
            &tx,
        )
        .await;
        assert!(matches!(
            rx.recv().await,
            Some((_, SessionEvent::Interrupted))
        ));
        assert!(playback.lock().unwrap().is_empty());
        assert!(playback.lock().unwrap().generation() > gen0);
    }

    #[tokio::test]
    async fn parses_tool_call_into_action_event() {
        let playback = Arc::new(Mutex::new(PlaybackQueue::new()));
        let (tx, mut rx) = mpsc::channel(16);
        handle_server_json(
            "chisa",
            r#"{"toolCall":{"functionCalls":[{"id":"c1","name":"npc_action","args":{"cmd":"follow","player":"Ali"}}]}}"#,
            &playback,
            &tx,
        )
        .await;
        match rx.recv().await {
            Some((_, SessionEvent::Action { call_id, name, args })) => {
                assert_eq!(call_id, "c1");
                assert_eq!(name, "npc_action");
                assert_eq!(args["cmd"], "follow");
            }
            other => panic!("expected Action, got {other:?}"),
        }
    }
}
