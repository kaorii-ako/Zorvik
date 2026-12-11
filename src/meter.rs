use serde_json::Value;

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    /// Whole prompt, cached + fresh.
    pub prompt: u64,
    pub cached: u64,
    pub generated: u64,
    pub gen_tps: f64,
    pub secs: f64,
}

impl Turn {
    /// From the final stream chunk. llama.cpp `timings` is exact; else OpenAI `usage` (Ollama, others).
    pub fn from_chunk(v: &Value, secs: f64) -> Option<Turn> {
        let n = |v: &Value, k: &str| v[k].as_u64();
        let t = &v["timings"];
        if let (Some(fresh), Some(cache), Some(generated)) =
            (n(t, "prompt_n"), n(t, "cache_n"), n(t, "predicted_n"))
        {
            let tps = t["predicted_per_second"].as_f64().unwrap_or(0.0);
            return Some(Turn {
                prompt: fresh + cache,
                cached: cache,
                generated,
                gen_tps: tps,
                secs,
            });
        }
        let u = &v["usage"];
        let generated = n(u, "completion_tokens")?;
        Some(Turn {
            prompt: n(u, "prompt_tokens").unwrap_or(0),
            cached: n(&u["prompt_tokens_details"], "cached_tokens").unwrap_or(0),
            generated,
            gen_tps: if secs > 0.0 {
                generated as f64 / secs
            } else {
                0.0
            },
            secs,
        })
    }

    pub fn hit_pct(&self) -> f64 {
        if self.prompt == 0 {
            0.0
        } else {
            100.0 * self.cached as f64 / self.prompt as f64
        }
    }
}

impl std::fmt::Display for Turn {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "prompt {} | cached {} ({:.0}%) | fresh {} | generated {} | {:.1} tok/s | {:.1}s",
            self.prompt,
            self.cached,
            self.hit_pct(),
            self.prompt - self.cached,
            self.generated,
            self.gen_tps,
            self.secs
        )
    }
}

#[derive(Default, Debug)]
pub struct Session {
    pub turns: Vec<Turn>,
    /// Index into `turns` where each user turn started.
    pub starts: Vec<usize>,
}

impl Session {
    pub fn start_turn(&mut self) {
        self.starts.push(self.turns.len());
    }

    /// Model calls since the last user turn started, summed.
    pub fn last_turn(&self) -> Turn {
        let from = self
            .starts
            .last()
            .copied()
            .unwrap_or(0)
            .min(self.turns.len());
        sum(&self.turns[from..])
    }

    pub fn total(&self) -> Turn {
        sum(&self.turns)
    }
}

fn sum(turns: &[Turn]) -> Turn {
    {
        let mut s = turns.iter().fold(Turn::default(), |a, t| Turn {
            prompt: a.prompt + t.prompt,
            cached: a.cached + t.cached,
            generated: a.generated + t.generated,
            gen_tps: 0.0,
            secs: a.secs + t.secs,
        });
        let gen_secs: f64 = turns
            .iter()
            .filter(|t| t.gen_tps > 0.0)
            .map(|t| t.generated as f64 / t.gen_tps)
            .sum();
        s.gen_tps = if gen_secs > 0.0 {
            s.generated as f64 / gen_secs
        } else {
            0.0
        };
        s
    }
}

#[test]
fn last_turn_sums_since_start() {
    let t = |p, c, g| Turn {
        prompt: p,
        cached: c,
        generated: g,
        gen_tps: 10.0,
        secs: 1.0,
    };
    let mut s = Session::default();
    s.start_turn();
    s.turns.push(t(100, 0, 10));
    s.start_turn();
    s.turns.push(t(200, 150, 5));
    s.turns.push(t(300, 250, 5));
    let l = s.last_turn();
    assert_eq!((l.prompt, l.cached, l.generated), (500, 400, 10));
    assert_eq!(s.total().prompt, 600);
}

#[test]
fn parses_llamacpp_and_openai() {
    let l: Value = serde_json::from_str(r#"{"timings":{"cache_n":90,"prompt_n":10,"predicted_n":8,"predicted_per_second":40.0},"usage":{"prompt_tokens":1,"completion_tokens":1}}"#).unwrap();
    let t = Turn::from_chunk(&l, 1.0).unwrap();
    assert_eq!(
        (t.prompt, t.cached, t.generated, t.hit_pct()),
        (100, 90, 8, 90.0)
    );
    let o: Value = serde_json::from_str(r#"{"usage":{"prompt_tokens":50,"completion_tokens":20,"prompt_tokens_details":{"cached_tokens":40}}}"#).unwrap();
    let t = Turn::from_chunk(&o, 2.0).unwrap();
    assert_eq!((t.prompt, t.cached, t.gen_tps), (50, 40, 10.0));
    assert!(Turn::from_chunk(&serde_json::json!({"choices":[]}), 1.0).is_none());
}
