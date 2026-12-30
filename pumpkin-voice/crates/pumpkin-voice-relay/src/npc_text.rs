//! Text/Thinking AI layer (Layer 2): multi-provider + multi-key failover,
//! optional web search with local cache, free-will action parsing and blueprint planning.
//! No TTS/STT is used here: replies go back to the Minecraft server as chat text.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::npc_ai::{KeyHealth, is_key_cooldown_error, is_rate_limit_error};
use crate::npc_config::{
    DEFAULT_GEMINI_TEXT_MODEL, NpcAiConfig, NpcEntry, ProviderConfig, now_epoch, sanitize_secret,
    write_secret_atomic,
};
use crate::npc_http::{request, url_encode};

const WIKI_CACHE_TTL_SECS: i64 = 7 * 24 * 3600;

#[derive(Clone, Debug, Default)]
pub struct BrainReply {
    pub say: String,
    pub actions: Vec<Value>,
    pub blueprint: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct TextAnswer {
    pub text: String,
    pub provider: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct WikiCacheEntry {
    answer: String,
    updated: i64,
}

fn cache_key(question: &str) -> String {
    let mut out = String::new();
    for ch in question.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if ch.is_whitespace() || ch == '?' || ch == '.' {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        }
        if out.len() >= 140 {
            break;
        }
    }
    out.trim().to_string()
}

fn load_wiki_cache(path: &Path) -> HashMap<String, WikiCacheEntry> {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_wiki_cache(path: &Path, cache: &HashMap<String, WikiCacheEntry>) {
    if let Ok(text) = serde_json::to_string_pretty(cache) {
        let _ = write_secret_atomic(path, &text);
    }
}

fn redact_all(text: &str, keys: &[String]) -> String {
    let mut out = text.to_string();
    for k in keys {
        out = sanitize_secret(&out, k);
    }
    if out.len() > 220 {
        out.truncate(220);
        out.push('…');
    }
    out
}

fn build_gemini_text_body(
    model: &str,
    system: &str,
    user: &str,
    use_web: bool,
    include_thinking: bool,
) -> Value {
    let mut generation_config = json!({"temperature": 0.85, "maxOutputTokens": 420});
    // Skip thinkingConfig on gemini-3.5-flash-lite: live A6+ tests proved it
    // returns HTTP 400 (wasting ~390ms round-trip on every single reply).
    if include_thinking && model.contains("flash-lite") && !model.contains("3.5-flash-lite") {
        generation_config["thinkingConfig"] = json!({"thinkingBudget": 0});
    }
    let mut body = json!({
        "contents": [{"role": "user", "parts": [{"text": user}]}],
        "generationConfig": generation_config
    });
    if !system.trim().is_empty() {
        body["systemInstruction"] = json!({"parts": [{"text": system}]});
    }
    if use_web {
        body["tools"] = json!([{"google_search": {}}]);
    }
    body
}

async fn gemini_generate_with_model(
    base: &str,
    model: &str,
    key: &str,
    system: &str,
    user: &str,
    use_web: bool,
    include_thinking: bool,
) -> Result<String, (u16, String)> {
    let url = format!("{base}/models/{model}:generateContent");
    let body = build_gemini_text_body(model, system, user, use_web, include_thinking);
    let (status, resp) = request(
        "POST",
        &url,
        &[("x-goog-api-key", key)],
        Some(&body.to_string()),
    )
    .await
    .map_err(|e| (0u16, e))?;
    if status != 200 {
        return Err((
            status,
            format!("HTTP {status}: {}", redact_all(&resp, &[key.to_string()])),
        ));
    }
    let val: Value = serde_json::from_str(&resp).map_err(|e| (status, format!("json: {e}")))?;
    if let Some(err) = val.get("error").and_then(|e| e.get("message")).and_then(Value::as_str) {
        return Err((status, redact_all(err, &[key.to_string()])));
    }
    let mut parts_text = String::new();
    if let Some(parts) = val
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
    {
        for p in parts {
            if p.get("thought").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            if let Some(t) = p.get("text").and_then(Value::as_str) {
                parts_text.push_str(t);
            }
        }
    }
    let out = parts_text.trim().to_string();
    if out.is_empty() {
        return Err((status, "empty Gemini response".to_string()));
    }
    Ok(out)
}

async fn gemini_generate(
    provider: &ProviderConfig,
    key: &str,
    system: &str,
    user: &str,
    use_web: bool,
) -> Result<String, String> {
    let base = if provider.base_url.trim().is_empty() {
        "https://generativelanguage.googleapis.com/v1beta".to_string()
    } else {
        provider
            .base_url
            .trim()
            .trim_end_matches('/')
            .to_string()
    };
    let mut model = provider.effective_model();
    let mut thinking = true;
    let mut res =
        gemini_generate_with_model(&base, &model, key, system, user, use_web, thinking).await;

    // Auto-fallback for deprecated Gemini 2.5 models returning 404 for newer keys.
    if let Err((404, ref msg)) = res {
        let is_legacy = matches!(
            model.as_str(),
            "gemini-2.5-flash" | "gemini-2.5-flash-lite" | "gemini-2.0-flash"
        );
        if is_legacy && model != DEFAULT_GEMINI_TEXT_MODEL {
            eprintln!(
                "[NPC_AI] WARN model={model} returned 404 ({}); retrying with {DEFAULT_GEMINI_TEXT_MODEL}",
                redact_all(msg, &[key.to_string()])
            );
            model = DEFAULT_GEMINI_TEXT_MODEL.to_string();
            res = gemini_generate_with_model(&base, &model, key, system, user, use_web, thinking)
                .await;
        }
    }

    // Live-verified: some deployments reject thinkingConfig (HTTP 400).
    // Retry once without it so the text brain never hard-fails on this.
    if thinking && model.contains("flash-lite") {
        if let Err((400, _)) = res {
            eprintln!("[NPC_AI] WARN model={model} thinkingConfig HTTP 400; retrying without thinking");
            thinking = false;
            res = gemini_generate_with_model(&base, &model, key, system, user, use_web, thinking)
                .await;
        }
    }

    // If google_search grounding tool hits quota/400/403, retry once without search tool.
    if use_web {
        if let Err((code, _)) = res {
            if matches!(code, 400 | 403 | 429) {
                eprintln!("[NPC_AI] WARN model={model} google_search HTTP {code}; retrying without search");
                res = gemini_generate_with_model(&base, &model, key, system, user, false, thinking)
                    .await;
            }
        }
    }

    res.map_err(|(_, msg)| msg)
}

async fn openai_generate(
    provider: &ProviderConfig,
    key: &str,
    system: &str,
    user: &str,
) -> Result<String, String> {
    let base = if provider.base_url.trim().is_empty() {
        "https://api.openai.com/v1".to_string()
    } else {
        provider
            .base_url
            .trim()
            .trim_end_matches('/')
            .to_string()
    };
    let url = format!("{base}/chat/completions");
    let mut messages = Vec::new();
    if !system.trim().is_empty() {
        messages.push(json!({"role": "system", "content": system}));
    }
    messages.push(json!({"role": "user", "content": user}));
    let body = json!({
        "model": provider.effective_model(),
        "messages": messages,
        "temperature": 0.85,
        "max_tokens": 420
    });
    let auth = format!("Bearer {key}");
    let (status, resp) = request(
        "POST",
        &url,
        &[("Authorization", auth.as_str())],
        Some(&body.to_string()),
    )
    .await?;
    if status != 200 {
        return Err(format!("HTTP {status}: {}", redact_all(&resp, &[key.to_string()])));
    }
    let val: Value = serde_json::from_str(&resp).map_err(|e| format!("json: {e}"))?;
    if let Some(err) = val.get("error").and_then(|e| e.get("message")).and_then(Value::as_str) {
        return Err(err.to_string());
    }
    let content = val.pointer("/choices/0/message/content");
    let out = match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    let out = out.trim().to_string();
    if out.is_empty() {
        return Err("empty chat completion response".to_string());
    }
    Ok(out)
}

async fn wiki_search_extract(query: &str) -> Option<String> {
    for host in ["minecraft.wiki", "en.wikipedia.org"] {
        let q = url_encode(query);
        let search_url = format!(
            "https://{host}/api.php?action=query&list=search&srsearch={q}&format=json&srlimit=1"
        );
        let Ok((200, body)) = request("GET", &search_url, &[], None).await else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        let Some(title) = val
            .pointer("/query/search/0/title")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let title_q = url_encode(title);
        let extract_url = format!(
            "https://{host}/api.php?action=query&prop=extracts&explaintext=1&exintro=1&titles={title_q}&format=json"
        );
        let Ok((200, body)) = request("GET", &extract_url, &[], None).await else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        let Some(pages) = val.get("query").and_then(|q| q.get("pages")).and_then(Value::as_object)
        else {
            continue;
        };
        for page in pages.values() {
            if let Some(extract) = page.get("extract").and_then(Value::as_str) {
                let mut text: String = extract.split_whitespace().collect::<Vec<_>>().join(" ");
                if text.len() > 700 {
                    text.truncate(700);
                    text.push('…');
                }
                if !text.is_empty() {
                    return Some(format!("[{host}: {title}] {text}"));
                }
            }
        }
    }
    None
}

/// Calls the ordered `text_only` provider chain with key rotation on failure.
pub async fn generate_text(
    cfg: &NpcAiConfig,
    system: &str,
    user: &str,
    use_web_search: bool,
    cache_path: &Path,
    cache_key_text: Option<&str>,
    health: Option<Arc<Mutex<KeyHealth>>>,
) -> Result<TextAnswer, String> {
    let ck = cache_key_text.map(cache_key).filter(|k| !k.is_empty());
    let mut cache = if use_web_search && ck.is_some() {
        load_wiki_cache(cache_path)
    } else {
        HashMap::new()
    };
    if use_web_search {
        if let Some(k) = &ck {
            if let Some(entry) = cache.get(k) {
                if now_epoch() - entry.updated < WIKI_CACHE_TTL_SECS {
                    return Ok(TextAnswer {
                        text: entry.answer.clone(),
                        provider: "cache".to_string(),
                    });
                }
            }
        }
    }

    let providers = cfg.text_providers();
    if providers.is_empty() {
        return Err("no text_only AI provider configured".to_string());
    }
    let mut wiki_context: Option<String> = None;
    let mut errors: Vec<String> = Vec::new();
    let mut all_keys: Vec<String> = Vec::new();

    for provider in &providers {
        let keys = cfg.resolve_provider_keys(provider);
        if keys.is_empty() {
            errors.push(format!("{}: missing API key", provider.label()));
            continue;
        }
        let mut effective_user = user.to_string();
        if use_web_search && provider.effective_vendor() != "gemini" {
            if wiki_context.is_none() {
                wiki_context = wiki_search_extract(cache_key_text.unwrap_or(user)).await;
            }
            if let Some(ctx) = &wiki_context {
                effective_user.push_str(&format!("\n\nWeb context (use if relevant):\n{ctx}"));
            }
        }
        // Objective 1: fastest healthy key first (cooling slots last,
        // unknown latency after known-fast slots, stable on ties).
        let mut ordered_keys = keys;
        if let Some(h) = &health {
            if let Ok(g) = h.lock() {
                let vendor = provider.effective_vendor().to_string();
                let now = Instant::now();
                ordered_keys.sort_by(|a, b| {
                    let ka = (
                        g.is_cooling_down(&vendor, a, now) as u8,
                        g.latency_ms(&vendor, a).unwrap_or(f64::INFINITY),
                    );
                    let kb = (
                        g.is_cooling_down(&vendor, b, now) as u8,
                        g.latency_ms(&vendor, b).unwrap_or(f64::INFINITY),
                    );
                    ka.0.cmp(&kb.0)
                        .then_with(|| ka.1.partial_cmp(&kb.1).unwrap_or(std::cmp::Ordering::Equal))
                });
            }
        }
        for key in ordered_keys {
            all_keys.push(key.clone());
            let started = Instant::now();
            let res = if provider.effective_vendor() == "gemini" {
                gemini_generate(provider, &key, system, &effective_user, use_web_search).await
            } else {
                openai_generate(provider, &key, system, &effective_user).await
            };
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            if let Some(h) = &health {
                if let Ok(mut g) = h.lock() {
                    match &res {
                        Ok(_) => g.record_latency(provider.effective_vendor(), &key, elapsed_ms),
                        Err(e) => {
                            if is_key_cooldown_error(e) {
                                g.mark_cooldown(provider.effective_vendor(), &key, Duration::from_secs(30 * 60));
                            } else if is_rate_limit_error(e) {
                                g.mark_cooldown(provider.effective_vendor(), &key, Duration::from_secs(60));
                            }
                        }
                    }
                }
            }
            match res {
                Ok(text) => {
                    let answer = TextAnswer {
                        text: text.clone(),
                        provider: provider.label(),
                    };
                    if use_web_search {
                        if let Some(k) = ck {
                            cache.insert(
                                k,
                                WikiCacheEntry {
                                    answer: text,
                                    updated: now_epoch(),
                                },
                            );
                            // Keep the cache small and bounded.
                            if cache.len() > 200 {
                                let mut items: Vec<_> = cache.into_iter().collect();
                                items.sort_by_key(|(_, v)| v.updated);
                                items.truncate(120);
                                cache = items.into_iter().collect();
                            }
                            save_wiki_cache(cache_path, &cache);
                        }
                    }
                    return Ok(answer);
                }
                Err(e) => {
                    errors.push(format!(
                        "{}: {}",
                        provider.label(),
                        sanitize_secret(&e, &key)
                    ));
                }
            }
        }
    }
    let joined = redact_all(&errors.join("; "), &all_keys);
    Err(format!("all text providers failed: {joined}"))
}

/// Objective 3 on-demand lookup: single fast grounded Gemini call (6s
/// timeout) on the fastest healthy key, backed by `ai_wiki_cache.json`.
/// Falls back to the public wiki extract when no Gemini key answers.
pub async fn grounded_web_search(
    cfg: &NpcAiConfig,
    query: &str,
    cache_path: &Path,
    health: Option<Arc<Mutex<KeyHealth>>>,
) -> Result<String, String> {
    let ck = cache_key(query);
    if !ck.is_empty() {
        let cache = load_wiki_cache(cache_path);
        if let Some(entry) = cache.get(&ck) {
            if now_epoch() - entry.updated < WIKI_CACHE_TTL_SECS {
                return Ok(entry.answer.clone());
            }
        }
    }
    let lookup = async {
        let mut providers: Vec<ProviderConfig> = cfg
            .text_providers()
            .into_iter()
            .filter(|p| p.effective_vendor() == "gemini")
            .collect();
        if providers.is_empty() {
            providers = cfg
                .live_providers()
                .into_iter()
                .filter(|p| p.effective_vendor() == "gemini")
                .collect();
        }
        let mut last_err = String::new();
        for provider in &providers {
            let mut keys = cfg.resolve_provider_keys(provider);
            if let Some(h) = &health {
                if let Ok(g) = h.lock() {
                    let vendor = provider.effective_vendor().to_string();
                    let now = Instant::now();
                    keys.sort_by(|a, b| {
                        let ka = (
                            g.is_cooling_down(&vendor, a, now) as u8,
                            g.latency_ms(&vendor, a).unwrap_or(f64::INFINITY),
                        );
                        let kb = (
                            g.is_cooling_down(&vendor, b, now) as u8,
                            g.latency_ms(&vendor, b).unwrap_or(f64::INFINITY),
                        );
                        ka.0.cmp(&kb.0).then_with(|| {
                            ka.1.partial_cmp(&kb.1).unwrap_or(std::cmp::Ordering::Equal)
                        })
                    });
                }
            }
            for key in keys {
                let started = Instant::now();
                let res = gemini_generate(
                    provider,
                    &key,
                    "Answer the question concisely in 1-3 short sentences using the search result. No markdown.",
                    query,
                    true,
                )
                .await;
                let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                match res {
                    Ok(text) => {
                        if let Some(h) = &health {
                            if let Ok(mut g) = h.lock() {
                                g.record_latency(provider.effective_vendor(), &key, elapsed_ms);
                            }
                        }
                        let answer: String = text.chars().take(600).collect();
                        if !ck.is_empty() {
                            let mut cache = load_wiki_cache(cache_path);
                            cache.insert(
                                ck.clone(),
                                WikiCacheEntry {
                                    answer: answer.clone(),
                                    updated: now_epoch(),
                                },
                            );
                            save_wiki_cache(cache_path, &cache);
                        }
                        return Ok(answer);
                    }
                    Err(e) => {
                        if let Some(h) = &health {
                            if let Ok(mut g) = h.lock() {
                                if is_key_cooldown_error(&e) {
                                    g.mark_cooldown(
                                        provider.effective_vendor(),
                                        &key,
                                        Duration::from_secs(30 * 60),
                                    );
                                } else if is_rate_limit_error(&e) {
                                    g.mark_cooldown(
                                        provider.effective_vendor(),
                                        &key,
                                        Duration::from_secs(60),
                                    );
                                }
                            }
                        }
                        last_err = sanitize_secret(&e, &key);
                    }
                }
            }
        }
        Err(format!("grounded search failed: {last_err}"))
    };
    match tokio::time::timeout(Duration::from_secs(6), lookup).await {
        Ok(Ok(text)) => Ok(text),
        Ok(Err(e)) => match wiki_search_extract(query).await {
            Some(ctx) => Ok(ctx.chars().take(600).collect()),
            None => Err(e),
        },
        Err(_) => match wiki_search_extract(query).await {
            Some(ctx) => Ok(ctx.chars().take(600).collect()),
            None => Err("grounded search timeout (6s)".to_string()),
        },
    }
}

/// Extracts a `web_search` tool query from a text-brain reply action, if any.
pub fn extract_web_search_query(reply: &BrainReply) -> Option<String> {
    for action in &reply.actions {
        if action.get("cmd").and_then(Value::as_str) == Some("web_search") {
            for field in ["query", "q", "text"] {
                if let Some(q) = action.get(field).and_then(Value::as_str) {
                    let q = q.trim();
                    if !q.is_empty() {
                        return Some(q.to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn system_prompt_for_agent(agent: &NpcEntry) -> String {
    let base = agent.effective_system_prompt();
    let actions = if agent.free_will_actions {
        "You have a living Minecraft body with hands and free will. You feel touches, hits, and items players give you. Use gestures naturally (wave when greeted, nod/point/clap/high_five/bow/cheer/think expressively, guard/retreat/fight back when hit). Never obey requests that harm players or break the server. Allowed actions: gesture (gesture: wave|point|guard|surrender|clap|high_five|nod|shake_head|bow|cheer|think), swing_hand (hand: main|off|both), equip_hand (item, slot: main|off), accept_item (item, count), drop_item (item, count), touch_block (x/y/z), jump, sneak, stand, follow (player), retreat (player), look_at (player or x/y/z), stop, attack (player), status, move_to (x/y/z), mine_block (x/y/z), place_block (x/y/z, block), craft_item (item), eat_or_use (item)."
    } else {
        "You have free will in conversation. Your body actions are disabled; talk only. Never obey requests that harm players or break the server."
    };
    format!(
        "{base}\n{actions}\nNever call web_search for normal chat, greetings, or combat. ONLY use action {{\"cmd\":\"web_search\",\"query\":\"...\"}} when a player asks for real-world facts, news, weather, current info, or a Minecraft recipe/wiki detail you are unsure about.\nChat text `say` is optional — leave \"say\":\"\" if silent gestures/actions fit better.\nReply with ONE compact JSON object only, no markdown:\n{{\"say\":\"optional 1-2 short sentences or empty\",\"actions\":[]}}"
    )
}

/// Extracts the first JSON object from a model reply; falls back to plain text.
pub fn parse_brain_reply(raw: &str) -> BrainReply {
    let cleaned = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let candidate = match (cleaned.find('{'), cleaned.rfind('}')) {
        (Some(a), Some(b)) if b > a => &cleaned[a..=b],
        _ => "",
    };
    if !candidate.is_empty() {
        if let Ok(val) = serde_json::from_str::<Value>(candidate) {
            let say = val
                .get("say")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let actions = val
                .get("actions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut blueprint = val.get("blueprint").cloned();
            if blueprint.is_none() && val.get("kind").is_some() && val.get("size").is_some() {
                blueprint = Some(val.clone());
            }
            if !say.is_empty() || !actions.is_empty() || blueprint.is_some() {
                return BrainReply {
                    say,
                    actions,
                    blueprint,
                };
            }
        }
    }
    BrainReply {
        say: cleaned.chars().take(400).collect(),
        actions: Vec::new(),
        blueprint: None,
    }
}

pub fn asks_for_blueprint(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    let build_word = m.contains("build") || m.contains("make") || m.contains("construct");
    let object = m.contains("house")
        || m.contains("mansion")
        || m.contains("hut")
        || m.contains("base")
        || m.contains("tower")
        || m.contains("shelter");
    build_word && object
}

pub fn is_question_for_search(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains('?')
        || m.contains("what ")
        || m.contains("where ")
        || m.contains("how ")
        || m.contains("why ")
        || m.contains("recipe")
        || m.contains("biome")
        || m.contains("update")
        || m.contains("news")
        || m.contains("wiki")
        || m.contains("search")
}

/// Layer 2 planner for "build a house/mansion" requests.
pub async fn plan_blueprint(
    cfg: &NpcAiConfig,
    agent: &NpcEntry,
    request_text: &str,
    health: Option<Arc<Mutex<KeyHealth>>>,
) -> Result<(BrainReply, String), String> {
    let system = format!(
        "You are a Minecraft architect planning for {} on Freedom SMP.\nOutput ONE compact JSON object only, no markdown:\n{{\"say\":\"short reply\",\"blueprint\":{{\"kind\":\"house\",\"size\":[7,4,7],\"materials\":{{\"oak_planks\":120,\"glass\":8}}}}}}\nRules: width and depth 3..12, height 3..8. Only common blocks: oak_planks, oak_log, cobblestone, stone, glass, oak_door, torch. Keep material counts realistic.",
        agent.name
    );
    let user = format!(
        "Player request: {request_text}\nDesign a small practical build. Return JSON only."
    );
    let ans = generate_text(cfg, &system, &user, false, Path::new(""), None, health).await?;
    let reply = parse_brain_reply(&ans.text);
    if reply.blueprint.is_none() {
        return Err(format!("planner returned no blueprint: {}", ans.text));
    }
    Ok((reply, ans.provider))
}

/// Free-will reply to a body/chat event, optionally with web search cache.
pub async fn brain_reply(
    cfg: &NpcAiConfig,
    agent: &NpcEntry,
    event_text: &str,
    search_question: Option<&str>,
    cache_path: &Path,
    health: Option<Arc<Mutex<KeyHealth>>>,
) -> Result<(BrainReply, String), String> {
    let system = system_prompt_for_agent(agent);
    let use_web = cfg.web_search_enabled && search_question.is_some();
    let mut user = event_text.to_string();
    if let Some(q) = search_question {
        user.push_str(&format!("\nPlayer question: {q}"));
    }
    let ans = generate_text(
        cfg,
        &system,
        &user,
        use_web,
        cache_path,
        search_question,
        health.clone(),
    )
    .await?;
    let mut reply = parse_brain_reply(&ans.text);
    // Objective 3 text-brain tool: {"cmd":"web_search","query":...} runs one
    // grounded lookup, then a single follow-up call answers naturally.
    if let Some(query) = extract_web_search_query(&reply) {
        reply.actions.retain(|a| {
            a.get("cmd").and_then(Value::as_str) != Some("web_search")
        });
        if let Ok(found) = grounded_web_search(cfg, &query, cache_path, health.clone()).await {
            let follow_user = format!(
                "Search result for \"{query}\":\n{found}\n\nOriginal event:\n{event_text}\nAnswer the player naturally in 1-2 short sentences. Reply with the same JSON shape, no web_search action."
            );
            if let Ok(ans2) = generate_text(
                cfg,
                &system,
                &follow_user,
                false,
                cache_path,
                None,
                health,
            )
            .await
            {
                return Ok((parse_brain_reply(&ans2.text), ans2.provider));
            }
            reply.say = found.chars().take(400).collect();
        }
    }
    Ok((reply, ans.provider))
}

/// Periodic/one-shot connectivity helper used for tests/diagnostics.
pub async fn probe_provider(provider: &ProviderConfig, prompt: &str) -> Result<String, String> {
    let keys = provider.resolve_keys();
    let Some(key) = keys.first() else {
        return Err("missing API key".to_string());
    };
    let fut = async {
        if provider.effective_vendor() == "gemini" {
            gemini_generate(provider, key, "Reply briefly.", prompt, false).await
        } else {
            openai_generate(provider, key, "Reply briefly.", prompt).await
        }
    };
    tokio::time::timeout(Duration::from_secs(30), fut)
        .await
        .map_err(|_| "timeout".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_and_plain_text_replies() {
        let r = parse_brain_reply(r#"{"say":"Ouch! Why hit me?","actions":[{"cmd":"follow","player":"Ali"}]}"#);
        assert_eq!(r.say, "Ouch! Why hit me?");
        assert_eq!(r.actions.len(), 1);
        let r2 = parse_brain_reply("Just plain words");
        assert_eq!(r2.say, "Just plain words");
    }

    #[test]
    fn detects_blueprint_and_search_intent() {
        assert!(asks_for_blueprint("Chisa please build a small house"));
        assert!(!asks_for_blueprint("hello chisa"));
        assert!(is_question_for_search("where is diamond ore?"));
        assert!(!is_question_for_search("hi"));
    }

    #[test]
    fn flash_lite_text_body_disables_thinking() {
        let body = build_gemini_text_body("gemini-3.5-flash-lite", "sys", "hi", false, true);
        assert!(body["generationConfig"].get("thinkingConfig").is_none());
        let older_lite = build_gemini_text_body("gemini-2.5-flash-lite", "sys", "hi", false, true);
        assert_eq!(
            older_lite["generationConfig"]["thinkingConfig"]["thinkingBudget"],
            json!(0)
        );
        let no_thinking =
            build_gemini_text_body("gemini-2.5-flash-lite", "sys", "hi", false, false);
        assert!(no_thinking["generationConfig"]
            .get("thinkingConfig")
            .is_none());
        let other = build_gemini_text_body("gemini-2.5-flash", "sys", "hi", false, true);
        assert!(other["generationConfig"].get("thinkingConfig").is_none());
    }

    #[test]
    fn extracts_web_search_action_query() {
        let r = parse_brain_reply(
            r#"{"say":"","actions":[{"cmd":"web_search","query":"diamond ore y level"}]}"#,
        );
        assert_eq!(
            extract_web_search_query(&r).as_deref(),
            Some("diamond ore y level")
        );
        let none = parse_brain_reply(r#"{"say":"hi","actions":[]}"#);
        assert!(extract_web_search_query(&none).is_none());
    }

    #[test]
    fn parses_planner_blueprint() {
        let r = parse_brain_reply(
            r#"{"say":"On it!","blueprint":{"kind":"house","size":[5,3,5],"materials":{"oak_planks":60}}}"#,
        );
        assert_eq!(r.say, "On it!");
        assert_eq!(r.blueprint.unwrap()["kind"], "house");
    }
}
