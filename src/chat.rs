use crate::meter::Turn;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::time::Instant;

pub struct Client {
    pub url: String,
    pub api_key: Option<String>,
    pub model: String,
    /// llama-server slot to pin this conversation to, so its prefix stays cached.
    pub slot: Option<u32>,
}

/// Set by the TUI (Esc) to stop the current stream; cleared before each command.
/// shortcut: checked per streamed chunk only; a running tool (bash up to its timeout) isn't interrupted.
pub static CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub enum Delta<'a> {
    Text(&'a str),
    Reasoning(&'a str),
}

impl Client {
    /// Stream one completion. Calls `on` per delta, returns the assistant text, its tool calls and the token meter.
    /// With `tools` set, llama-server (--jinja) builds a lazy grammar from the JSON schemas, so call arguments are
    /// constrained to the schema once the model starts a call.
    pub fn stream(
        &self,
        messages: &[Value],
        tools: Option<&Value>,
        mut on: impl FnMut(Delta),
    ) -> Result<(String, Vec<Value>, Turn), String> {
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
            "stream_options": {"include_usage": true},
            "cache_prompt": crate::config::cut(),
            // Cap per call: a looping reasoning model otherwise streams until killed (phase 8 bench: 9K+ tokens, no
            // tool call). shortcut: fixed 4096, raise or make it a config key if real answers get cut off.
            "max_tokens": 4096,
        });
        if let Some(s) = self.slot {
            body["id_slot"] = s.into();
        }
        if let Some(t) = tools {
            body["tools"] = t.clone();
        }
        let mut req = ureq::post(format!("{}/v1/chat/completions", self.url));
        if let Some(k) = &self.api_key {
            req = req.header("Authorization", format!("Bearer {k}"));
        }
        let start = Instant::now();
        let resp = req.send_json(&body).map_err(|e| format!("request: {e}"))?;
        let (mut text, mut calls, mut turn) = (String::new(), Vec::<Value>::new(), None);
        for line in BufReader::new(resp.into_body().into_reader()).lines() {
            let line = line.map_err(|e| format!("stream: {e}"))?;
            if CANCEL.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("interrupted".into());
            }
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            if data == "[DONE]" {
                break;
            }
            let v: Value =
                serde_json::from_str(data).map_err(|e| format!("bad chunk: {e}: {data}"))?;
            if let Some(e) = v.get("error") {
                return Err(format!("server: {e}"));
            }
            let d = &v["choices"][0]["delta"];
            if let Some(s) = d["reasoning_content"].as_str() {
                on(Delta::Reasoning(s));
            }
            if let Some(s) = d["content"].as_str() {
                text.push_str(s);
                on(Delta::Text(s));
            }
            // Tool calls arrive in pieces keyed by index: id/name once, arguments as string fragments.
            for tc in d["tool_calls"].as_array().into_iter().flatten() {
                let i = tc["index"].as_u64().unwrap_or(calls.len() as u64) as usize;
                if i >= calls.len() {
                    calls.resize(i + 1, json!({"type": "function", "id": "", "function": {"name": "", "arguments": ""}}));
                }
                let c = &mut calls[i];
                for (dst, src) in [
                    ("id", &tc["id"]),
                    ("name", &tc["function"]["name"]),
                    ("arguments", &tc["function"]["arguments"]),
                ] {
                    if let Some(s) = src.as_str() {
                        let slot = if dst == "id" {
                            &mut c["id"]
                        } else {
                            &mut c["function"][dst]
                        };
                        *slot = format!("{}{s}", slot.as_str().unwrap_or("")).into();
                    }
                }
            }
            turn = Turn::from_chunk(&v, start.elapsed().as_secs_f64()).or(turn);
        }
        Ok((text, calls, turn.unwrap_or_default()))
    }
}
