//! Undo: snapshot the working tree into a shadow git repo (never touches the project's own .git).
//! Undoing a turn reverse-applies only that turn's diff, so later turns and user edits stay.
use crate::config::cache_dir;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Checkpoints {
    dir: PathBuf,
    root: PathBuf,
    /// User turns so far (1-based numbering shown to the user).
    pub n: usize,
    /// (turn, tree before its first edit batch, tree at turn end) for turns that edited.
    pub turns: Vec<(usize, String, String)>,
}

impl Checkpoints {
    pub fn new(root: &Path) -> Result<Self, String> {
        let mut h = DefaultHasher::new();
        root.hash(&mut h);
        let c = Checkpoints {
            dir: cache_dir()
                .join("ckpt")
                .join(format!("{:016x}", h.finish())),
            root: root.into(),
            n: 0,
            turns: vec![],
        };
        if !c.dir.join("HEAD").exists() {
            std::fs::create_dir_all(&c.dir).map_err(|e| e.to_string())?;
            c.git(&["init", "-q"], None)?;
            std::fs::create_dir_all(c.dir.join("info")).map_err(|e| e.to_string())?;
            std::fs::write(c.dir.join("info/exclude"), ".zorvik/\n").map_err(|e| e.to_string())?;
        }
        Ok(c)
    }

    fn git(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let mut child = Command::new("git")
            .arg("--git-dir")
            .arg(&self.dir)
            .arg("--work-tree")
            .arg(&self.root)
            .args(args)
            .current_dir(&self.root)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("checkpoint: git: {e}"))?;
        if let Some(i) = input {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(i)
                .map_err(|e| e.to_string())?;
        }
        let o = child.wait_with_output().map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(format!(
                "checkpoint: git {}: {}",
                args[0],
                String::from_utf8_lossy(&o.stderr).trim()
            ));
        }
        Ok(o.stdout)
    }

    /// Tree id of the working tree as it is now (.gitignore honoured).
    // shortcut: non-git projects without .gitignore snapshot everything (e.g. node_modules), slow on huge trees; add a size cap if it bites.
    pub fn snapshot(&self) -> Result<String, String> {
        self.git(&["add", "-A", "."], None)?;
        Ok(String::from_utf8_lossy(&self.git(&["write-tree"], None)?)
            .trim()
            .to_string())
    }

    /// Revert one turn's file changes (default: the last turn that edited). Fails without touching
    /// anything if a later change overlaps the same lines.
    pub fn undo(&mut self, turn: Option<usize>) -> Result<usize, String> {
        let i = match turn {
            None => self.turns.len().checked_sub(1),
            Some(n) => self.turns.iter().position(|t| t.0 == n),
        }
        .ok_or("no edits to undo for that turn")?;
        let (n, before, after) = self.turns[i].clone();
        let diff = self.git(&["diff", "--binary", &before, &after], None)?;
        if !diff.is_empty() {
            self.git(&["apply", "-R", "--whitespace=nowarn", "-"], Some(&diff))?;
        }
        self.turns.remove(i);
        Ok(n)
    }
}

#[test]
fn undo_middle_turn() {
    let root = std::env::temp_dir().join(format!("zorvik-ckpt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let w = |f: &str, s: &str| std::fs::write(root.join(f), s).unwrap();
    let r = |f: &str| std::fs::read_to_string(root.join(f)).ok();
    let mut c = Checkpoints::new(&root).unwrap();
    let turn = |c: &mut Checkpoints, n: usize, edit: &dyn Fn()| {
        let before = c.snapshot().unwrap();
        edit();
        let after = c.snapshot().unwrap();
        c.turns.push((n, before, after));
    };
    turn(&mut c, 1, &|| {
        w("a.txt", "one\ntwo\nthree\nfour\nfive\nsix\nseven\n")
    });
    turn(&mut c, 2, &|| {
        w("a.txt", "ONE\ntwo\nthree\nfour\nfive\nsix\nseven\n");
        w("b.txt", "turn2\n")
    });
    turn(&mut c, 3, &|| {
        w("a.txt", "ONE\ntwo\nthree\nfour\nfive\nsix\nSEVEN\n");
        w("c.txt", "turn3\n")
    });
    assert_eq!(c.undo(Some(2)), Ok(2));
    assert_eq!(
        r("a.txt").unwrap(),
        "one\ntwo\nthree\nfour\nfive\nsix\nSEVEN\n"
    );
    assert_eq!(r("b.txt"), None);
    assert_eq!(r("c.txt").unwrap(), "turn3\n");
    assert!(c.undo(Some(2)).is_err());
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&c.dir);
}
