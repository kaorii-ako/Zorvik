//! Skills: folders with a SKILL.md (frontmatter name + description, then the body). Only name + one-line
//! description go in the system prompt; load_skill returns the body and the paths of bundled files, which the
//! model then reads or runs with the normal tools.
use std::path::{Path, PathBuf};

pub struct Skill {
    pub name: String,
    pub desc: String,
    pub dir: PathBuf,
}

/// Skill roots, later wins on the same name: ~/.claude/skills (if import), ~/.config/zorvik/skills,
/// <root>/.claude/skills (if import), <root>/.zorvik/skills.
pub fn scan(root: &Path, import: bool) -> Vec<Skill> {
    let home = crate::config::home();
    let mut dirs = vec![];
    if import {
        dirs.push(home.join(".claude/skills"));
    }
    dirs.push(crate::config::config_dir().join("skills"));
    if import {
        dirs.push(root.join(".claude/skills"));
    }
    dirs.push(root.join(".zorvik/skills"));
    let mut out: Vec<Skill> = vec![];
    for d in dirs {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for dir in entries {
            let Ok(text) = std::fs::read_to_string(dir.join("SKILL.md")) else {
                continue;
            };
            let (name, desc, _) = parse(&text);
            let name = name
                .unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into());
            out.retain(|s| s.name != name);
            out.push(Skill {
                name,
                desc: one_line(&desc),
                dir,
            });
        }
    }
    out
}

/// System prompt block, empty if there are no skills.
pub fn index(skills: &[Skill]) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut s = "\n\n# Skills\nCall load_skill with a name when a task matches its description.\n"
        .to_string();
    for k in skills {
        s += &format!("- {}: {}\n", k.name, k.desc);
    }
    s
}

/// Body of a skill plus its bundled files (absolute paths, read/run on demand).
pub fn load(skills: &[Skill], name: &str) -> Result<String, String> {
    let k = skills
        .iter()
        .find(|k| k.name == name)
        .ok_or_else(|| format!("no skill {name}"))?;
    let text = std::fs::read_to_string(k.dir.join("SKILL.md")).map_err(|e| e.to_string())?;
    let mut out = parse(&text).2.trim().to_string();
    let mut files = vec![];
    let mut stack = vec![k.dir.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p != k.dir.join("SKILL.md") {
                files.push(p);
            }
        }
    }
    files.sort();
    if !files.is_empty() {
        // shortcut: lists every file; cap or tree-summarize if a skill ships hundreds.
        out += &format!(
            "\n\nBundled files (read or run them only when needed), base dir {}:\n",
            k.dir.display()
        );
        for f in files {
            out += &format!("- {}\n", f.strip_prefix(&k.dir).unwrap_or(&f).display());
        }
    }
    Ok(out)
}

/// (name, description, body) from `---` frontmatter. Handles quoted values and `>`/`|` block scalars.
fn parse(text: &str) -> (Option<String>, String, &str) {
    let Some(rest) = text.strip_prefix("---") else {
        return (None, String::new(), text);
    };
    let Some(end) = rest.find("\n---") else {
        return (None, String::new(), text);
    };
    let (front, body) = (
        &rest[..end],
        rest[end + 4..].trim_start_matches(|c| c != '\n'),
    );
    let (mut name, mut desc) = (None, String::new());
    let lines: Vec<&str> = front.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        let mut v = v.trim().to_string();
        if matches!(v.as_str(), ">" | "|" | ">-" | "|-" | "") {
            v = lines[i + 1..]
                .iter()
                .take_while(|l| l.starts_with(' '))
                .map(|l| l.trim())
                .collect::<Vec<_>>()
                .join(" ");
        }
        let v = v.trim_matches(|c| c == '"' || c == '\'').to_string();
        match k.trim() {
            "name" => name = Some(v),
            "description" => desc = v,
            _ => {}
        }
    }
    (name, desc, body)
}

/// First line, capped at 160 chars.
fn one_line(s: &str) -> String {
    let l = s.lines().next().unwrap_or("").trim();
    if l.len() > 160 {
        format!("{}…", &l[..l.floor_char_boundary(159)])
    } else {
        l.to_string()
    }
}

#[test]
fn skill_load() {
    let d = std::env::temp_dir().join(format!("zorvik-skill-{}", std::process::id()));
    let k = d.join(".zorvik/skills/fmt");
    std::fs::create_dir_all(k.join("scripts")).unwrap();
    std::fs::write(
        k.join("SKILL.md"),
        "---\nname: fmt\ndescription: >\n  Format code\n  nicely.\n---\nRun scripts/f.sh.\n",
    )
    .unwrap();
    std::fs::write(k.join("scripts/f.sh"), "true").unwrap();
    let s = scan(&d, false);
    let s: Vec<_> = s.into_iter().filter(|k| k.name == "fmt").collect();
    assert_eq!(s[0].desc, "Format code nicely.");
    assert!(index(&s).contains("- fmt: Format code nicely."));
    let body = load(&s, "fmt").unwrap();
    assert!(
        body.starts_with("Run scripts/f.sh.")
            && body.contains("- scripts/f.sh")
            && !body.contains("name:")
    );
    std::fs::remove_dir_all(d).unwrap();
}
