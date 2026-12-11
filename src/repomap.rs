//! Repo map: tree-sitter tags -> file graph (file that references a name -> file that defines it) ->
//! PageRank personalized to the task -> compact outline of the top definitions, within a token budget.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use tree_sitter_tags::{TagsConfiguration, TagsContext};

fn tags_config(ext: &str) -> Option<TagsConfiguration> {
    let js = tree_sitter_javascript::TAGS_QUERY;
    let ts = format!("{js}\n{}", tree_sitter_typescript::TAGS_QUERY);
    match ext {
        "rs" => TagsConfiguration::new(
            tree_sitter_rust::LANGUAGE.into(),
            tree_sitter_rust::TAGS_QUERY,
            "",
        ),
        "py" => TagsConfiguration::new(
            tree_sitter_python::LANGUAGE.into(),
            tree_sitter_python::TAGS_QUERY,
            "",
        ),
        "js" | "jsx" | "mjs" | "cjs" => {
            TagsConfiguration::new(tree_sitter_javascript::LANGUAGE.into(), js, "")
        }
        "ts" => TagsConfiguration::new(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), &ts, ""),
        "tsx" => TagsConfiguration::new(tree_sitter_typescript::LANGUAGE_TSX.into(), &ts, ""),
        _ => return None,
    }
    .ok()
}

struct File {
    path: String,
    /// (name, 1-based line, trimmed line text)
    defs: Vec<(String, usize, String)>,
    refs: Vec<String>,
}

/// Hash of every tracked/untracked file's path, size and mtime: changes when any file does.
pub fn signature(root: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let out = Command::new("git")
        .args(["ls-files", "-co", "--exclude-standard"])
        .current_dir(root)
        .output()
        .map(|o| o.stdout)
        .unwrap_or_default();
    for p in String::from_utf8_lossy(&out).lines() {
        p.hash(&mut h);
        if let Ok(m) = std::fs::metadata(root.join(p)) {
            m.len().hash(&mut h);
            m.modified().ok().hash(&mut h);
        }
    }
    h.finish()
}

fn parse(root: &Path) -> Vec<File> {
    // shortcut: reparses every file on every call; cache by mtime when repos get big enough to feel it.
    let Ok(out) = Command::new("git")
        .args(["ls-files", "-co", "--exclude-standard"])
        .current_dir(root)
        .output()
    else {
        return vec![];
    };
    let mut configs: HashMap<String, Option<TagsConfiguration>> = HashMap::new();
    let mut cx = TagsContext::new();
    let mut files = vec![];
    for path in String::from_utf8_lossy(&out.stdout).lines() {
        let ext = path.rsplit('.').next().unwrap_or("").to_string();
        let Some(cfg) = configs
            .entry(ext.clone())
            .or_insert_with(|| tags_config(&ext))
        else {
            continue;
        };
        let Ok(src) = std::fs::read(root.join(path)) else {
            continue;
        };
        if src.len() > 300_000 {
            continue; // generated or vendored; not worth outlining
        }
        let Ok((tags, _)) = cx.generate_tags(cfg, &src, None) else {
            continue;
        };
        let mut f = File {
            path: path.to_string(),
            defs: vec![],
            refs: vec![],
        };
        for t in tags.flatten() {
            let name = String::from_utf8_lossy(&src[t.name_range.clone()]).to_string();
            if t.is_definition {
                let line = String::from_utf8_lossy(&src[t.line_range.clone()])
                    .trim()
                    .chars()
                    .take(110)
                    .collect();
                f.defs.push((name, t.span.start.row + 1, line));
            } else {
                f.refs.push(name);
            }
        }
        files.push(f);
    }
    files
}

/// Outline of the definitions most relevant to `task`, at most ~`budget` tokens. Empty if nothing to map.
pub fn map(root: &Path, task: &str, budget: usize) -> String {
    let files = parse(root);
    let words: HashSet<String> = task
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '.')
        .filter(|w| w.len() >= 3)
        .map(str::to_lowercase)
        .collect();
    let hot = |name: &str| words.contains(&name.to_lowercase());
    let mut definers: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        for (name, ..) in &f.defs {
            definers.entry(name).or_default().push(i);
        }
    }
    // Edges: f -> g for each reference in f to a name g defines; names the task mentions weigh 10x.
    let n = files.len();
    let mut w: Vec<HashMap<usize, f64>> = vec![HashMap::new(); n];
    let mut uses: HashMap<&str, f64> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        for r in &f.refs {
            let Some(gs) = definers.get(r.as_str()) else {
                continue;
            };
            *uses.entry(r).or_default() += 1.0;
            for &g in gs.iter().filter(|&&g| g != i) {
                *w[i].entry(g).or_default() += if hot(r) { 10.0 } else { 1.0 } / gs.len() as f64;
            }
        }
    }
    // Personalization: files the task names or that define names the task mentions.
    let mut p: Vec<f64> = files
        .iter()
        .map(|f| {
            let file = f.path.rsplit('/').next().unwrap_or("").to_lowercase();
            let stem = file.split('.').next().unwrap_or("").to_string();
            let named = words.contains(&file)
                || words.contains(&stem)
                || words.contains(&f.path.to_lowercase());
            1.0 + if named { 20.0 } else { 0.0 }
                + 5.0 * f.defs.iter().filter(|d| hot(&d.0)).count() as f64
        })
        .collect();
    let total: f64 = p.iter().sum();
    p.iter_mut().for_each(|x| *x /= total.max(1e-9));
    let rank = pagerank(&w, &p);

    let mut defs: Vec<(f64, usize, usize)> = vec![]; // (score, file, def)
    for (i, f) in files.iter().enumerate() {
        for (j, (name, ..)) in f.defs.iter().enumerate() {
            let s = rank[i]
                * (1.0 + uses.get(name.as_str()).copied().unwrap_or(0.0)).sqrt()
                * if hot(name) { 10.0 } else { 1.0 };
            defs.push((s, i, j));
        }
    }
    defs.sort_by(|a, b| b.0.total_cmp(&a.0));
    // shortcut: ~2.7 chars per token (measured on Qwen3.6 for this outline format); use the server tokenizer if it must be exact.
    let mut used = 0;
    let mut picked: Vec<(usize, usize)> = vec![];
    let mut seen_file = HashSet::new();
    for &(_, i, j) in &defs {
        let cost = (files[i].defs[j].2.len()
            + 6
            + if seen_file.contains(&i) {
                0
            } else {
                files[i].path.len() + 2
            })
            * 10
            / 27
            + 1;
        if used + cost > budget {
            break;
        }
        used += cost;
        seen_file.insert(i);
        picked.push((i, j));
    }
    // Group by file (best file first), lines in source order.
    let mut order: Vec<usize> = vec![];
    for &(i, _) in &picked {
        if !order.contains(&i) {
            order.push(i);
        }
    }
    let mut out = String::new();
    for i in order {
        out += &files[i].path;
        out += ":\n";
        let mut lines: Vec<&(String, usize, String)> = picked
            .iter()
            .filter(|p| p.0 == i)
            .map(|p| &files[i].defs[p.1])
            .collect();
        lines.sort_by_key(|d| d.1);
        lines.dedup_by_key(|d| d.1);
        for (_, line, text) in lines {
            out += &format!("{line:>5} {text}\n");
        }
    }
    out
}

fn pagerank(w: &[HashMap<usize, f64>], p: &[f64]) -> Vec<f64> {
    let out: Vec<f64> = w.iter().map(|e| e.values().sum()).collect();
    let mut r = p.to_vec();
    for _ in 0..30 {
        let dangling: f64 = (0..r.len()).filter(|&i| out[i] == 0.0).map(|i| r[i]).sum();
        let mut next: Vec<f64> = p.iter().map(|&x| 0.15 * x + 0.85 * dangling * x).collect();
        for (i, edges) in w.iter().enumerate() {
            for (&g, &x) in edges {
                next[g] += 0.85 * r[i] * x / out[i];
            }
        }
        r = next;
    }
    r
}

#[test]
fn maps_own_repo() {
    let m = map(
        Path::new(env!("CARGO_MANIFEST_DIR")),
        "compaction in the agent turn loop",
        600,
    );
    assert!(m.starts_with("src/agent.rs:"), "{m}");
    assert!(m.contains("pub fn turn"), "{m}");
    assert!(m.len() * 10 / 27 <= 650, "over budget: {}", m.len());
    // TS/Python/JS parse too.
    for ext in ["py", "js", "ts", "tsx"] {
        assert!(tags_config(ext).is_some(), "{ext}");
    }
}
