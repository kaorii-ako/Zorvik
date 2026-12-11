//! Subagents on one resident model: each role pinned to its own llama-server slot (own cached prefix), coordinated
//! through an append-only JSONL ledger. Parallel tasks queue on their role's slot, so parallelism <= slots.
use crate::agent::{Agent, Event, plan_steps};
use crate::chat::Client;
use crate::config::Config;
use crate::meter::Session;
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

pub const LEDGER: &str = ".zorvik/ledger.jsonl";

/// (name, role prompt, read-only). Order = slot order.
pub const ROLES: [(&str, &str, bool); 5] = [
    (
        "planner",
        "Role: planner. Inspect with read-only tools if needed, then reply with only a numbered list of steps, one line each, formatted `role: step` with role coder, explorer or tester. Fewest steps that do the task.",
        true,
    ),
    (
        "coder",
        "Role: coder. Make the change for your task with small edits, run the relevant tests, then reply with a 1-3 line summary.",
        false,
    ),
    (
        "reviewer",
        "Role: reviewer. Check the changes named in the ledger with read-only tools (read the files, git diff). Reply with a 1-3 line verdict: ok, or the concrete problems with path:line.",
        true,
    ),
    (
        "explorer",
        "Role: explorer. Find the code relevant to your task with read-only tools. Reply with a 1-3 line summary naming paths and lines.",
        true,
    ),
    (
        "tester",
        "Role: tester. Run the tests relevant to your task, change no files. Reply with a 1-3 line summary: pass/fail and failing names.",
        false,
    ),
];

/// Cap on a result written to the ledger / returned to the parent.
const SUMMARY_MAX: usize = 1000;

pub fn ledger_append(root: &Path, mut e: Value) {
    e["ts"] = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        .into();
    let p = root.join(LEDGER);
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    // One write per line with O_APPEND: parallel agents don't interleave inside a line.
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
    {
        let _ = f.write_all(format!("{e}\n").as_bytes());
    }
}

/// Ledger lines an agent working on a task with these deps may see: results and decisions of its deps only.
pub fn relevant(ledger: &str, deps: &[String]) -> Vec<Value> {
    ledger
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| {
            matches!(e["kind"].as_str(), Some("result" | "decision"))
                && deps.iter().any(|d| e["id"] == d.as_str())
        })
        .collect()
}

pub struct Task {
    pub id: String,
    pub role: usize,
    pub text: String,
    pub deps: Vec<String>,
}

pub struct Swarm<'a> {
    pub cfg: &'a Config,
    pub root: &'a Path,
    pub url: String,
    pub model: String,
    pub api_key: Option<String>,
    /// Per-slot context window.
    pub ctx: u32,
    /// System prompt shared by all roles; the role line is appended (so each slot caches its own prefix).
    pub system: String,
    /// One per server slot; locking it = owning the slot. Holds that slot's token meter.
    pub slots: Vec<Mutex<Session>>,
    pub log: &'a (dyn Fn(&str) + Sync),
}

pub struct Outcome {
    /// Final reply of the agent (full; the ledger keeps a capped copy).
    pub text: String,
    pub files: Vec<String>,
    pub ok: bool,
}

impl Swarm<'_> {
    /// Slot state files live in llama-server's --slot-save-path, one per (project, model, slot).
    fn slot_file(&self, slot: usize) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.root, &self.model).hash(&mut h);
        format!("{:016x}-slot{slot}.bin", h.finish())
    }

    /// POST /slots/{id}?action=save|restore. Errors if the server has no --slot-save-path or no such file.
    fn slot_action(&self, slot: usize, action: &str) -> Result<u64, String> {
        let v: Value = ureq::post(format!("{}/slots/{slot}?action={action}", self.url))
            .send_json(json!({"filename": self.slot_file(slot)}))
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())?;
        Ok(v[if action == "save" {
            "n_saved"
        } else {
            "n_restored"
        }]
        .as_u64()
        .unwrap_or(0))
    }

    /// Resume: load each slot's saved KV state, if any. Returns tokens restored per slot (None = nothing to restore / failed).
    pub fn restore(&self) -> Vec<Option<u64>> {
        (0..self.slots.len())
            .map(|s| {
                self.slot_action(s, "restore")
                    .map_err(|e| (self.log)(&format!("slot {s}: no restore ({e})")))
                    .ok()
            })
            .collect()
    }

    pub fn save(&self) {
        for s in 0..self.slots.len() {
            match self.slot_action(s, "save") {
                Ok(n) => (self.log)(&format!("slot {s}: saved {n} tokens")),
                Err(e) => (self.log)(&format!("slot {s}: save failed ({e})")),
            }
        }
    }

    /// Run one task on its role's slot (waits while another task holds it). Returns summary + file paths, never
    /// raw tool output. Calls needing a y/N are refused (parallel agents can't share the prompt).
    pub fn task(&self, t: &Task) -> Outcome {
        let (role, prompt, read_only) = ROLES[t.role];
        let slot = t.role % self.slots.len();
        let mut meter = self.slots[slot].lock().unwrap_or_else(|e| e.into_inner());
        ledger_append(
            self.root,
            json!({"kind": "claim", "id": t.id, "role": role, "slot": slot}),
        );
        let notes: String = relevant(
            &std::fs::read_to_string(self.root.join(LEDGER)).unwrap_or_default(),
            &t.deps,
        )
        .iter()
        .map(|e| {
            format!(
                "- {} {} ({}): {} files: {}\n",
                e["id"].as_str().unwrap_or(""),
                e["kind"].as_str().unwrap_or(""),
                e["role"].as_str().unwrap_or(""),
                e["text"].as_str().unwrap_or(""),
                e["files"]
            )
        })
        .collect();
        let client = Client {
            url: self.url.clone(),
            api_key: self.api_key.clone(),
            model: self.model.clone(),
            slot: Some(slot as u32),
        };
        let mut a = Agent {
            client: &client,
            cfg: self.cfg,
            root: self.root,
            msgs: vec![
                json!({"role": "system", "content": format!("{}\n\n{prompt}", self.system)}),
            ],
            session: Session::default(),
            malformed: 0,
            calls: 0,
            ckpt: None,
            plan_only: read_only,
            mode_override: None,
            ctx: self.ctx,
            skills: vec![],
            mcp: None,
            map_sig: None,
            id: t.id.clone(),
        };
        let input = if notes.is_empty() {
            format!("Task {}: {}", t.id, t.text)
        } else {
            format!("Task {}: {}\n\nLedger:\n{notes}", t.id, t.text)
        };
        (self.log)(&format!("{} [{role}, slot {slot}] {}", t.id, t.text));
        let mut files: Vec<String> = vec![];
        let r = a.turn(&input, &mut |_| false, &mut |e| match e {
            Event::Call(name, args) => {
                (self.log)(&format!(
                    "{} [{role}] {name} {}",
                    t.id,
                    args.to_string().chars().take(120).collect::<String>()
                ));
                let mut p = crate::tools::write_paths(name, args);
                if name == "read" {
                    p.extend(args["path"].as_str());
                }
                files.extend(
                    p.into_iter()
                        .filter(|p| !p.is_empty() && !files.iter().any(|f| f == p))
                        .map(String::from)
                        .collect::<Vec<_>>(),
                );
            }
            Event::Step(s) => (self.log)(&format!("{} [{role}] {s}", t.id)),
            _ => {}
        });
        meter.turns.extend(a.session.turns);
        drop(meter);
        let (text, ok) = match r {
            Ok(s) => (s, true),
            Err(e) => (format!("failed: {e}"), false),
        };
        let mut short = text.trim().to_string();
        if short.len() > SUMMARY_MAX {
            short = format!("{}…", &short[..short.floor_char_boundary(SUMMARY_MAX)]);
        }
        ledger_append(
            self.root,
            json!({"kind": "result", "id": t.id, "role": role, "ok": ok, "text": short, "files": files}),
        );
        Outcome { text, files, ok }
    }

    /// planner -> its steps (consecutive non-coder steps in parallel, coder steps one at a time) -> reviewer.
    /// Each task sees only the ledger results of earlier batches.
    pub fn run(&self, task: &str) -> Outcome {
        // Ids are unique per run (the ledger keeps every run): "<unix secs>.t<n>".
        let run = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let tid = |n: usize| format!("{run}.t{n}");
        ledger_append(
            self.root,
            json!({"kind": "task", "id": tid(0), "role": "planner", "text": task}),
        );
        let plan = self.task(&Task {
            id: tid(0),
            role: 0,
            text: task.into(),
            deps: vec![],
        });
        let mut steps: Vec<Task> = plan_steps(&plan.text)
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (role, text) = match s
                    .split_once(':')
                    .map(|(r, t)| (r.trim().trim_matches('*').to_lowercase(), t.trim()))
                {
                    Some((r, t))
                        if ROLES.iter().any(|x| x.0 == r) && r != "planner" && r != "reviewer" =>
                    {
                        (ROLES.iter().position(|x| x.0 == r).unwrap(), t)
                    }
                    _ => (1, s.as_str()),
                };
                Task {
                    id: tid(i + 1),
                    role,
                    text: text.into(),
                    deps: vec![],
                }
            })
            .collect();
        if steps.is_empty() {
            steps.push(Task {
                id: tid(1),
                role: 1,
                text: task.into(),
                deps: vec![],
            });
        }
        for s in &steps {
            ledger_append(
                self.root,
                json!({"kind": "task", "id": s.id, "role": ROLES[s.role].0, "text": s.text}),
            );
        }
        let mut done = vec![tid(0)];
        let mut files: Vec<String> = vec![];
        let mut i = 0;
        while i < steps.len() {
            let n = if steps[i].role == 1 {
                1
            } else {
                steps[i..].iter().take_while(|s| s.role != 1).count()
            };
            let batch: Vec<Task> = steps[i..i + n]
                .iter()
                .map(|s| Task {
                    id: s.id.clone(),
                    role: s.role,
                    text: s.text.clone(),
                    deps: done.clone(),
                })
                .collect();
            let outs: Vec<Outcome> = std::thread::scope(|sc| {
                let hs: Vec<_> = batch.iter().map(|t| sc.spawn(|| self.task(t))).collect();
                hs.into_iter()
                    .map(|h| {
                        h.join().unwrap_or(Outcome {
                            text: "panicked".into(),
                            files: vec![],
                            ok: false,
                        })
                    })
                    .collect()
            });
            for o in outs {
                files.extend(
                    o.files
                        .into_iter()
                        .filter(|f| !files.contains(f))
                        .collect::<Vec<_>>(),
                );
            }
            done.extend(batch.into_iter().map(|t| t.id));
            i += n;
        }
        let id = tid(steps.len() + 1);
        ledger_append(
            self.root,
            json!({"kind": "task", "id": id, "role": "reviewer", "text": task}),
        );
        let review = self.task(&Task {
            id,
            role: 2,
            text: format!("Review the work done for: {task}"),
            deps: done,
        });
        Outcome {
            text: review.text,
            files,
            ok: review.ok,
        }
    }
}

/// Read-only explorer in its own context: answers `question` and returns at most 300 words with path:line refs.
pub fn explore(parent: &Agent, question: &str) -> Result<String, String> {
    let system = parent.msgs[0]["content"].as_str().unwrap_or("");
    let mut a = Agent {
        client: parent.client,
        cfg: parent.cfg,
        root: parent.root,
        msgs: vec![json!({"role": "system", "content": format!(
            "{system}\n\nRole: explorer. Answer the question with read-only tools. Reply with at most 300 words: findings with path:line refs, no preamble."
        )})],
        session: Session::default(),
        malformed: 0,
        calls: 0,
        ckpt: None,
        plan_only: true,
        mode_override: None,
        ctx: parent.ctx,
        skills: vec![],
        mcp: None,
        id: "explore".into(),
        map_sig: None,
    };
    let text = a.turn(question, &mut |_| false, &mut |_| {})?;
    Ok(cap_words(&text, 300))
}

fn cap_words(s: &str, n: usize) -> String {
    let w: Vec<&str> = s.split_whitespace().collect();
    if w.len() <= n {
        s.trim().to_string()
    } else {
        format!("{} …", w[..n].join(" "))
    }
}

#[test]
fn explore_summary_capped() {
    let long = "word ".repeat(400);
    assert_eq!(cap_words(&long, 300).split_whitespace().count(), 301);
    assert_eq!(cap_words(" a b ", 300), "a b");
}

#[test]
fn ledger_filters_by_deps_and_kind() {
    let l = r#"{"kind":"task","id":"t1","text":"x"}
{"kind":"claim","id":"t1","role":"coder"}
{"kind":"result","id":"t1","role":"coder","text":"fixed"}
{"kind":"result","id":"t2","role":"coder","text":"other"}
{"kind":"decision","id":"t1","text":"use y"}
not json"#;
    let r = relevant(l, &["t1".into()]);
    assert_eq!(r.len(), 2);
    assert_eq!(r[0]["text"], "fixed");
    assert_eq!(r[1]["kind"], "decision");
}
