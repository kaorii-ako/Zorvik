use super::*;
/// "allow bash cargo test?" -> "bash": what "always" remembers.
pub fn key(q: &str) -> &str {
    q.split(' ').nth(1).unwrap_or("")
}

/// Hard-wrap one text block at `w` chars. shortcut: counts chars, so wide (CJK/emoji) chars overflow; use unicode-width if that shows.
pub fn wrap(
    out: &mut Vec<(Line<'static>, Option<usize>)>,
    text: &str,
    st: Style,
    w: usize,
    tag: Option<usize>,
) {
    for l in text.split('\n') {
        let c: Vec<char> = l.chars().collect();
        if c.is_empty() {
            out.push((Line::default(), tag));
        }
        for ch in c.chunks(w.max(1)) {
            out.push((Line::styled(ch.iter().collect::<String>(), st), tag));
        }
    }
}

/// Unified-ish diff of an edit/write/patch call, from its arguments.
pub fn diff(name: &str, a: &Value) -> String {
    let edits = |path: &Value, e: &Value| {
        let mut s = format!("--- {}\n", path.as_str().unwrap_or(""));
        for b in e.as_array().into_iter().flatten() {
            for (k, m) in [("search", '-'), ("replace", '+')] {
                for l in b[k].as_str().unwrap_or("").lines() {
                    s += &format!("{m}{l}\n");
                }
            }
        }
        s
    };
    match name {
        "edit" => edits(&a["path"], &a["edits"]),
        "patch" => a["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| edits(&f["path"], &f["edits"]))
            .collect(),
        "write" => {
            format!("+++ {}\n", a["path"].as_str().unwrap_or(""))
                + &a["content"]
                    .as_str()
                    .unwrap_or("")
                    .lines()
                    .map(|l| format!("+{l}\n"))
                    .collect::<String>()
        }
        _ => String::new(),
    }
}

pub fn wrap_plain(s: &str, w: usize) -> Vec<String> {
    let mut out = vec![];
    for l in s.split('\n') {
        let c: Vec<char> = l.chars().collect();
        if c.is_empty() {
            out.push(String::new());
        }
        out.extend(c.chunks(w.max(1)).map(|ch| ch.iter().collect::<String>()));
    }
    out
}
