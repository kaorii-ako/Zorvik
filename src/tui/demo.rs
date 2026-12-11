use super::*;
use serde_json::json;

fn script() -> Vec<Msg> {
    vec![
        Msg::User("fix the failing slugify test".into()),
        Msg::TurnStart(1),
        Msg::Think("The test probably checks repeated spaces. Read the test, then the function.".into()),
        Msg::Text("I'll look at the test first.\n\n```python\nassert slugify(\"a  b\") == \"a-b\"\n```\n".into()),
        Msg::Call("read".into(), json!({"path": "test_slug.py"})),
        Msg::Result("import unittest\nfrom slug import slugify\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual(slugify(\"a  b\"), \"a-b\")".into()),
        Msg::Call("edit".into(), json!({"path": "slug.py", "edits": [{"search": "return s.lower().replace(\" \", \"-\")", "replace": "return \"-\".join(s.lower().split())"}]})),
        Msg::Result("edited slug.py".into()),
        Msg::Call("bash".into(), json!({"command": "python3 -m unittest"})),
        Msg::Result("F\nFAIL: test (test_slug.T)\nAssertionError: 'a--b' != 'a-b'\n[exit 1]".into()),
        Msg::Ask("allow bash python3 -m unittest -v?".into(), true),
        Msg::Call("bash".into(), json!({"command": "python3 -m unittest -v"})),
        Msg::Result("test (test_slug.T) ... ok\n\nOK".into()),
        Msg::Tasks(vec!["Read the parser".into(), "Add unicode handling".into(), "Write tests".into()], 1),
        Msg::Text("Fixed: repeated spaces now collapse into one dash.".into()),
        Msg::TurnEnd(1, true),
        Msg::Done,
    ]
}

pub fn run() -> Result<(), String> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(
            "--tui-demo needs a terminal; run it inside a tty, or use -p/--plain for piped output"
                .to_string(),
        );
    }
    let mut app = App::new(
        "qwen3.6-35b".into(),
        "llamacpp".into(),
        "reads".into(),
        32768,
        "auto",
        &help(std::path::Path::new("/nonexistent")),
    );
    app.cwd = "~/code/myapp".into();
    app.busy = true;
    let (tx, rx) = channel();
    let (in_tx, _in_rx) = channel::<String>();
    let (rep_tx, rep_rx) = channel::<bool>();
    let (setup_tx, _setup_rx) = channel::<()>();
    std::thread::spawn(move || {
        for m in script() {
            std::thread::sleep(Duration::from_millis(600));
            let ask = matches!(m, Msg::Ask(..));
            if tx.send(m).is_err() {
                return;
            }
            if ask && rep_rx.recv().is_err() {
                return;
            }
        }
        loop {
            std::thread::sleep(Duration::from_secs(3600));
            let _ = &tx;
        }
    });
    let mut term = ratatui::init();
    term_on();
    let r = ui_loop(&mut term, &mut app, rx, in_tx, rep_tx, setup_tx);
    term_off();
    ratatui::restore();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_script_renders() {
        let mut a = App::new(
            "m".into(),
            "llamacpp".into(),
            "reads".into(),
            1000,
            "mono",
            "",
        );
        for m in script() {
            let _ = a.msg(m);
        }
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        t.draw(|f| a.draw(f)).unwrap();
        assert!(a.items.len() > 5);
    }
}
