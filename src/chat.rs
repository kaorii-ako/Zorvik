use crate::meter::Turn;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::time::Instant;

pub struct Client {
    pub url: String,
    pub api_key: Option<String>,
    pub model: String,
    /// llama-server slot to pin this conversation to, so its prefix stays cached.
    pub slot: Option<u32>,
}

pub enum Delta<'a> {
    Text(&'a str),
    Reasoning(&'a str),
}

impl Client {
    /// Stream one completion. Calls `on` per delta, returns the assistant text and the token meter.
    pub fn stream(&self, messages: &[Value], mut on: impl FnMut(Delta)) -> Result<(String, Turn), String> {
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
            "stream_options": {"include_usage": true},
            "cache_prompt": true,
        });
        if let Some(s) = self.slot {
            body["id_slot"] = s.into();
        }
        let mut req = ureq::post(format!("{}/v1/chat/completions", self.url));
        if let Some(k) = &self.api_key {
            req = req.header("Authorization", format!("Bearer {k}"));
        }
        let start = Instant::now();
        let resp = req.send_json(&body).map_err(|e| format!("request: {e}"))?;
        let (mut text, mut turn) = (String::new(), None);
        for line in BufReader::new(resp.into_body().into_reader()).lines() {
            let line = line.map_err(|e| format!("stream: {e}"))?;
            let Some(data) = line.strip_prefix("data: ") else { continue };
            if data == "[DONE]" {
                break;
            }
            let v: Value = serde_json::from_str(data).map_err(|e| format!("bad chunk: {e}: {data}"))?;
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
            turn = Turn::from_chunk(&v, start.elapsed().as_secs_f64()).or(turn);
        }
        Ok((text, turn.unwrap_or_default()))
    }
}
