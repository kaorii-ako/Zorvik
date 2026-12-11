use super::*;
/// "allow bash cargo test?" -> "bash": what "always" remembers.
pub fn key(q: &str) -> &str {
    q.split(' ').nth(1).unwrap_or("")
}

pub type Row = (Line<'static>, Option<usize>);
pub type WrapEntry = (usize, usize, Vec<Row>);

pub fn width(s: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(s)
}

pub fn cw(c: char) -> usize {
    unicode_width::UnicodeWidthChar::width(c).unwrap_or(0)
}

pub fn hard_cut(s: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let mut out = vec![];
    let mut cur = String::new();
    let mut n = 0;
    for c in s.chars() {
        let k = cw(c);
        if n + k > w && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            n = 0;
        }
        cur.push(c);
        n += k;
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

pub fn wrap_line(l: &str, w: usize, hang: usize) -> Vec<String> {
    let w = w.max(1);
    if width(l) <= w {
        return vec![l.to_string()];
    }
    let lead = l.len() - l.trim_start_matches(' ').len();
    let indent = " ".repeat((lead + hang).min(w / 2));
    let mut out: Vec<String> = vec![];
    let mut cur = l[..lead].to_string();
    let mut fresh = true;
    for word in l[lead..].split(' ') {
        let ww = width(word);
        if !fresh && width(&cur) + 1 + ww <= w {
            cur.push(' ');
            cur.push_str(word);
            continue;
        }
        if !fresh {
            out.push(std::mem::take(&mut cur));
            cur = indent.clone();
        }
        let room = w.saturating_sub(width(&cur)).max(1);
        if ww > room {
            let mut parts = hard_cut(word, room);
            let last = parts.pop().unwrap_or_default();
            for p in parts {
                cur.push_str(&p);
                out.push(std::mem::take(&mut cur));
                cur = indent.clone();
            }
            cur.push_str(&last);
        } else {
            cur.push_str(word);
        }
        fresh = false;
    }
    out.push(cur);
    out
}

pub fn wrap(out: &mut Vec<Row>, text: &str, st: Style, w: usize, tag: Option<usize>) {
    for l in text.split('\n') {
        for r in wrap_line(l, w, 0) {
            out.push((Line::styled(r, st), tag));
        }
    }
}

pub fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => match it.next() {
                Some('[') => {
                    for d in it.by_ref() {
                        if ('@'..='~').contains(&d) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(d) = it.next() {
                        if d == '\x07' || (d == '\x1b' && it.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            '\r' if it.peek() == Some(&'\n') => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn inline(l: &str, base: Style, code: Style, tick: &mut bool) -> Line<'static> {
    let mut spans = vec![];
    for (i, part) in l.split('`').enumerate() {
        if i > 0 {
            *tick = !*tick;
        }
        if !part.is_empty() {
            spans.push(Span::styled(
                part.to_string(),
                if *tick { code } else { base },
            ));
        }
    }
    Line::from(spans)
}

pub fn markdown(out: &mut Vec<Row>, text: &str, w: usize, th: &Theme) {
    let code = Style::new().fg(th.code);
    let mut fence = false;
    for l in text.split('\n') {
        let t = l.trim_start();
        if let Some(lang) = t.strip_prefix("```") {
            fence = !fence;
            if fence && !lang.trim().is_empty() {
                out.push((Line::styled(lang.trim().to_string(), th.dim()), None));
            }
            continue;
        }
        if fence {
            for r in hard_cut(l, w) {
                out.push((Line::styled(r, code), None));
            }
            continue;
        }
        let hashes = t.len() - t.trim_start_matches('#').len();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            for r in wrap_line(t[hashes..].trim(), w, 0) {
                out.push((
                    Line::styled(r, Style::new().add_modifier(Modifier::BOLD)),
                    None,
                ));
            }
            continue;
        }
        let lead = l.len() - t.len();
        let hang = if t.starts_with("- ") || t.starts_with("* ") {
            2
        } else {
            let d = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if d > 0 && t[d..].starts_with(". ") {
                d + 2
            } else {
                0
            }
        };
        let mut tick = false;
        for r in wrap_line(l, w, hang.min(w.saturating_sub(lead + 1))) {
            out.push((inline(&r, Style::new(), code, &mut tick), None));
        }
    }
}

pub fn diff(name: &str, a: &Value) -> Vec<(Kind, String)> {
    let mut d = vec![];
    let mut edits = |path: &Value, e: &Value| {
        d.push((Kind::File, path.as_str().unwrap_or("").to_string()));
        for b in e.as_array().into_iter().flatten() {
            for (k, m) in [("search", Kind::Del), ("replace", Kind::Add)] {
                for l in b[k].as_str().unwrap_or("").lines() {
                    d.push((m, l.to_string()));
                }
            }
        }
    };
    match name {
        "edit" => edits(&a["path"], &a["edits"]),
        "patch" => {
            for f in a["files"].as_array().into_iter().flatten() {
                edits(&f["path"], &f["edits"])
            }
        }
        "write" => {
            d.push((Kind::File, a["path"].as_str().unwrap_or("").to_string()));
            for l in a["content"].as_str().unwrap_or("").lines() {
                d.push((Kind::Add, l.to_string()));
            }
        }
        _ => {}
    }
    d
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

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| r.0.to_string()).collect()
    }

    #[test]
    fn cjk_fits_width() {
        let mut out = vec![];
        wrap(&mut out, &"漢字".repeat(20), Style::new(), 10, None);
        assert!(plain(&out).iter().all(|l| width(l) <= 10));
    }

    #[test]
    fn word_wrap_keeps_indent() {
        let r = wrap_line("  alpha beta gamma delta", 14, 2);
        assert_eq!(r, vec!["  alpha beta", "    gamma", "    delta"]);
    }

    #[test]
    fn ansi_renders_plain() {
        assert_eq!(sanitize("\x1b[31mred\x1b[0m\tx\x07\r\n"), "red    x\n");
        assert_eq!(sanitize("\x1b]0;title\x07ok"), "ok");
    }

    #[test]
    fn markdown_fences_and_headings() {
        let mut out = vec![];
        markdown(
            &mut out,
            "# Title\n```rust\nlet x = 1;\nunterminated",
            20,
            &Theme::NONE,
        );
        assert_eq!(
            plain(&out),
            vec!["Title", "rust", "let x = 1;", "unterminated"]
        );
        let mut out = vec![];
        markdown(&mut out, "- one two three four", 10, &Theme::NONE);
        assert_eq!(plain(&out), vec!["- one two", "  three", "  four"]);
    }
}
