//! Full-screen TUI (default on a terminal). The agent runs on a worker thread through the same `command` dispatch
//! as --plain; this side only renders its events and sends input lines, permission replies and Esc.
use super::{Ui, command, help, summary};
use ratatui::Frame;
use ratatui::crossterm::event::{
    self, Event as Term, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::crossterm::{execute, terminal};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};
use zorvik::agent::{Agent, Event};
use zorvik::chat::{CANCEL, Delta};
use zorvik::meter::{Session, Turn};

/// Worker -> UI.
pub enum Msg {
    TurnStart(usize),
    TurnEnd(usize, bool),
    Undone(usize),
    User(String),
    Text(String),
    Think(String),
    Call(String, Value),
    Result(String),
    Step(Turn),
    Note(String),
    /// Question for the y/n modal; bool = "always" allowed.
    Ask(String, bool),
    Tasks(Vec<String>, usize),
    Done,
    /// Worker asks the UI thread to suspend the TUI and run the CLI onboarding wizard.
    SuspendSetup,
}

/// What a key press asks the main loop to do.
#[derive(Debug, PartialEq)]
pub enum Out {
    Send(String),
    Reply(bool),
    Cancel,
    Quit,
}
mod app;
pub mod demo;
mod text;
pub mod theme;
mod view;
pub use app::*;
use text::*;
use theme::Theme;

/// Worker-side Ui: forwards events to the UI thread, blocks on its replies.
struct Bridge {
    tx: Sender<Msg>,
    rx: Receiver<bool>,
    log: Box<dyn Fn(&str) + Sync>,
}

impl Ui for Bridge {
    fn event(&mut self, e: Event) {
        let _ = self.tx.send(match e {
            Event::Delta(Delta::Text(s)) => Msg::Text(s.into()),
            Event::Delta(Delta::Reasoning(s)) => Msg::Think(s.into()),
            Event::Call(n, a) => Msg::Call(n.into(), a.clone()),
            Event::Result(r, _) => Msg::Result(r.into()),
            Event::Step(t) => Msg::Step(t),
            Event::Note(n) => Msg::Note(n.into()),
        });
    }
    fn ask(&mut self, why: &str) -> bool {
        // Dangerous calls always ask: no "always" for them.
        let can = !why.starts_with("dangerous") && !why.starts_with("write outside");
        let _ = self.tx.send(Msg::Ask(format!("allow {why}?"), can));
        self.rx.recv().unwrap_or(false)
    }
    fn log(&self) -> &(dyn Fn(&str) + Sync) {
        &*self.log
    }
    fn approve(&mut self, steps: Vec<String>) -> Option<Vec<String>> {
        // shortcut: no [e]dit in the TUI (needs leaving the alt screen for $EDITOR); use --plain to edit plans.
        self.tasks(&steps, 0);
        let _ = self.tx.send(Msg::Ask("run this plan?".into(), false));
        self.rx.recv().unwrap_or(false).then_some(steps)
    }
    fn tasks(&mut self, steps: &[String], cur: usize) {
        let _ = self.tx.send(Msg::Tasks(steps.to_vec(), cur));
    }
    fn turn_start(&mut self, n: usize) {
        let _ = self.tx.send(Msg::TurnStart(n));
    }
    fn turn_end(&mut self, n: usize, edited: bool) {
        let _ = self.tx.send(Msg::TurnEnd(n, edited));
    }
    fn undone(&mut self, n: usize) {
        let _ = self.tx.send(Msg::Undone(n));
    }
}

pub fn run(agent: &mut Agent, srv: &zorvik::server::Server) -> Result<(), String> {
    let mut app = App::new(
        srv.model.clone(),
        agent.cfg.backend.clone(),
        agent.cfg.mode.clone(),
        srv.ctx,
        &agent.cfg.theme,
        &help(agent.root),
    );
    app.cwd = home_short(agent.root);
    let (tx, rx) = channel();
    let (in_tx, in_rx) = channel::<String>();
    let (rep_tx, rep_rx) = channel();
    let (setup_tx, setup_rx) = channel::<()>();
    std::thread::scope(|s| {
        s.spawn(move || {
            let ltx = tx.clone();
            let mut ui = Bridge {
                tx,
                rx: rep_rx,
                log: Box::new(move |s: &str| drop(ltx.send(Msg::Note(s.into())))),
            };
            for line in in_rx {
                CANCEL.store(false, Ordering::Relaxed);
                if line.trim() == "/setup" {
                    let _ = ui.tx.send(Msg::SuspendSetup);
                    let _ = setup_rx.recv();
                    let _ = ui.tx.send(Msg::Done);
                    continue;
                }
                let go = command(agent, srv, &line, &mut ui);
                let _ = ui.tx.send(Msg::Done);
                if !go {
                    break;
                }
            }
        });
        host(&mut app, rx, in_tx, rep_tx, setup_tx)
    })
}

pub fn host(
    app: &mut App,
    rx: Receiver<Msg>,
    in_tx: Sender<String>,
    rep_tx: Sender<bool>,
    setup_tx: Sender<()>,
) -> Result<(), String> {
    let mut term = ratatui::init();
    term_on();
    let r = ui_loop(&mut term, app, rx, in_tx, rep_tx, setup_tx);
    CANCEL.store(true, Ordering::Relaxed);
    term_off();
    ratatui::restore();
    r
}

pub fn home_short(p: &std::path::Path) -> String {
    let s = p.display().to_string();
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && s.starts_with(&h) => format!("~{}", &s[h.len()..]),
        _ => s,
    }
}

static KITTY: AtomicBool = AtomicBool::new(false);

pub fn term_on() {
    let mut out = std::io::stdout();
    let _ = execute!(out, event::EnableMouseCapture, event::EnableBracketedPaste);
    if terminal::supports_keyboard_enhancement().unwrap_or(false) {
        KITTY.store(true, Ordering::Relaxed);
        let _ = execute!(
            out,
            event::PushKeyboardEnhancementFlags(
                event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            )
        );
    }
}

pub fn term_off() {
    let mut out = std::io::stdout();
    if KITTY.swap(false, Ordering::Relaxed) {
        let _ = execute!(out, event::PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        out,
        event::DisableBracketedPaste,
        event::DisableMouseCapture
    );
}

fn ui_loop(
    term: &mut ratatui::DefaultTerminal,
    app: &mut App,
    rx: Receiver<Msg>,
    in_tx: Sender<String>,
    rep: Sender<bool>,
    setup_tx: Sender<()>,
) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    loop {
        let mut todo = vec![];
        loop {
            match rx.try_recv() {
                Ok(Msg::SuspendSetup) => {
                    term_off();
                    ratatui::restore();
                    println!();
                    let global = zorvik::config::config_dir().join("config.toml");
                    match crate::wizard::run_interactive(&global) {
                        Ok(()) => println!("setup complete; restart zorvik to use the new config"),
                        Err(err) => println!("setup error: {err}"),
                    }
                    *term = ratatui::init();
                    term_on();
                    let _ = setup_tx.send(());
                }
                Ok(m) => todo.extend(app.msg(m)),
                Err(TryRecvError::Empty) => break,
                // Worker ended (/exit).
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        term.draw(|f| app.draw(f)).map_err(e)?;
        if event::poll(Duration::from_millis(30)).map_err(e)? {
            match event::read().map_err(e)? {
                Term::Key(k) => todo.extend(app.key(k)),
                Term::Mouse(m) => app.mouse(m),
                Term::Paste(p) => app.paste(&p),
                _ => {}
            }
        }
        for o in todo {
            match o {
                Out::Send(l) => drop(in_tx.send(l)),
                Out::Reply(b) => drop(rep.send(b)),
                Out::Cancel => CANCEL.store(true, Ordering::Relaxed),
                Out::Quit => return Ok(()),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Startup screen: model download + load with a visible stage
// list. The server starts on a worker thread; this side draws Progress events.
// ---------------------------------------------------------------------------

/// Start the backend with a visible startup screen. Falls back to plain
/// stderr progress when there is no terminal. Ctrl-C cancels: a partial
/// download keeps its `.part` for the next run.
pub fn boot(cfg: &zorvik::config::Config, cwd: &str) -> Result<zorvik::server::Server, String> {
    use std::io::IsTerminal;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::channel;
    use zorvik::download::Progress;

    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        // No screen possible; plain progress on stderr.
        return zorvik::server::start_ex(
            cfg,
            &AtomicBool::new(false),
            &zorvik::download::stderr_notify(),
        );
    }
    let cancel = AtomicBool::new(false);
    let (tx, rx) = channel::<Progress>();
    let notify = move |p: Progress| {
        let _ = tx.send(p);
    };
    let r = std::thread::scope(|s| {
        let c = &cancel;
        let h = s.spawn(move || zorvik::server::start_ex(cfg, c, &notify));
        boot_screen(&mut term_init(), &rx, &cancel, cwd)?;
        h.join()
            .map_err(|_| "startup thread panicked".to_string())?
    });
    if r.is_err() {
        ratatui::restore();
    } else {
        // Stay in raw mode until the TUI starts: keys typed while MCP servers connect
        // would otherwise be line-buffered and Enter would arrive as ctrl+j.
        let _ = execute!(std::io::stdout(), terminal::LeaveAlternateScreen);
    }
    r
}

fn term_init() -> ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>> {
    ratatui::init()
}

fn boot_screen(
    term: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
    rx: &Receiver<zorvik::download::Progress>,
    cancel: &std::sync::atomic::AtomicBool,
    cwd: &str,
) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    use zorvik::download::Progress;

    let mut stage: Option<&'static str> = None; // "download" | "load" | "ready"
    let mut dl: Option<(u64, u64, u64, u64)> = None; // done,total,speed,eta
    let mut log = String::new();
    let t0 = Instant::now();
    let e = |e: std::io::Error| e.to_string();
    loop {
        let done = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Progress::Stage(s)) => {
                stage = Some(s);
                if s == "load" {
                    dl = None;
                }
                false
            }
            Ok(Progress::Dl {
                done,
                total,
                speed,
                eta,
            }) => {
                dl = Some((done, total, speed, eta));
                false
            }
            Ok(Progress::Log(l)) => {
                log = l;
                false
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => true,
            Err(_) => false,
        };
        if event::poll(Duration::from_millis(10)).map_err(e)?
            && let Term::Key(k) = event::read().map_err(e)?
            && k.kind == KeyEventKind::Press
            && k.code == KeyCode::Char('c')
            && k.modifiers.contains(KeyModifiers::CONTROL)
        {
            cancel.store(true, Ordering::Relaxed);
            log = "cancelling…".into();
        }
        term.draw(|f| {
            f.render_widget(
                Paragraph::new(startup_lines(cwd, stage, dl.as_ref(), &log, t0.elapsed()))
                    .block(Block::bordered().title(" zorvik ")),
                f.area(),
            )
        })
        .map_err(e)?;
        if done {
            return Ok(());
        }
    }
}

fn startup_lines(
    cwd: &str,
    stage: Option<&'static str>,
    dl: Option<&(u64, u64, u64, u64)>,
    log: &str,
    elapsed: Duration,
) -> Vec<Line<'static>> {
    let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let spin = spinner[(elapsed.as_millis() / 80) as usize % spinner.len()];
    let th = Theme::detect();
    let mark = |on: bool, done: bool| -> (&'static str, Style) {
        if done {
            ("✓ ", Style::new().fg(th.ok))
        } else if on {
            ("▸ ", Style::new().fg(th.accent))
        } else {
            ("· ", th.dim())
        }
    };
    let (dl_mark, dl_style) = mark(
        stage == Some("download"),
        matches!(stage, Some("load") | Some("ready")),
    );
    let (ld_mark, ld_style) = mark(stage == Some("load"), stage == Some("ready"));
    let mut lines = vec![
        Line::from(vec![
            Span::styled("zorvik", th.title()),
            Span::raw(format!(" {}   {}", env!("CARGO_PKG_VERSION"), cwd)),
        ]),
        Line::from(""),
        Line::from("Starting your model".to_string()),
        Line::from(""),
        Line::from(vec![
            Span::styled(dl_mark, dl_style),
            Span::raw("Download model"),
        ]),
    ];
    if let Some((done, total, speed, eta)) = dl {
        let frac = if *total > 0 {
            (*done as f64 / *total as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let w = 24usize;
        let filled = (frac * w as f64) as usize;
        let bar = "▰".repeat(filled) + &"▱".repeat(w - filled);
        let left = if *eta == u64::MAX {
            "?".to_string()
        } else {
            format!("~{} min left", eta / 60)
        };
        lines.push(Line::from(format!(
            "  {bar}  {:.1} / {:.1} GB   {}   {left}",
            *done as f64 / 1e9,
            *total as f64 / 1e9,
            zorvik::download::rate(*speed as f64)
        )));
    }
    lines.push(Line::from(vec![
        Span::styled(ld_mark, ld_style),
        Span::raw(match stage {
            Some("load") => format!("{spin} Load into GPU"),
            Some("ready") => "Load into GPU".into(),
            _ => "Load into GPU".into(),
        }),
    ]));
    if !log.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("  · {}", zorvik::style::truncate_mid(log, 70)),
            th.dim(),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "First run only. The model is cached for next time.      ctrl+c cancel",
        th.dim(),
    )));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use serde_json::json;
    fn screen(app: &mut App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| app.draw(f)).unwrap();
        let b = t.backend().buffer();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| b[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
                    + "\n"
            })
            .collect()
    }
    fn app() -> App {
        let mut a = App::new(
            "qwen".into(),
            "llamacpp".into(),
            "reads".into(),
            1000,
            "mono",
            &help(std::path::Path::new("/nonexistent")),
        );
        a.msg(Msg::Step(Turn {
            prompt: 400,
            cached: 300,
            generated: 100,
            gen_tps: 50.0,
            secs: 1.0,
        }));
        a
    }
    #[test]
    fn chat_with_tool_call() {
        let mut a = app();
        a.key(KeyEvent::from(KeyCode::Char('h')));
        a.key(KeyEvent::from(KeyCode::Char('i')));
        assert_eq!(
            a.key(KeyEvent::from(KeyCode::Enter)),
            Some(Out::Send("hi".into()))
        );
        a.msg(Msg::Text("Fix:\n```rust\nlet x = 1;\n```".into()));
        a.msg(Msg::Call(
            "edit".into(),
            json!({"path":"a.rs","edits":[{"search":"x = 0","replace":"x = 1"}]}),
        ));
        a.msg(Msg::Result("ok".into()));
        a.msg(Msg::Done);
        a.key(KeyEvent::from(KeyCode::Enter));
        let s = screen(&mut a, 80, 24);
        assert_eq!(
            s,
            " zorvik                                                            qwen   reads\n\n    │ hi\n    │\n    │ Fix:\n    │ rust\n    │ let x = 1;\n    │ ▾ ✓ edit   a.rs                                                      +1 −1\n    │     - x = 0\n    │     + x = 1\n\n\n\n\n\n\n\n\n\n\n╭──────────────────────────────────────────────────────────────────────────────╮\n│ › Ask for a change, or type / for commands                                   │\n╰──────────────────────────────────────────────────────────────────────────────╯\n /help                      ctx ▰▰▰▰▱▱▱▱ 50%  cache 75%  50 tok/s  turn 500 tok\n"
        );
    }
    #[test]
    fn permission_modal() {
        let mut a = app();
        assert_eq!(a.msg(Msg::Ask("allow bash cargo test?".into(), true)), None);
        let s = screen(&mut a, 80, 24);
        assert_eq!(
            s,
            " zorvik                                                            qwen   reads\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n╭ Run this command? ───────────────────────────────────────────────────────────╮\n│ cargo test                                                                   │\n│                                                                              │\n│ y run once    n deny    a always allow bash this session                     │\n╰──────────────────────────────────────────────────────────────────────────────╯\n╭──────────────────────────────────────────────────────────────────────────────╮\n│ › Ask for a change, or type / for commands                                   │\n╰──────────────────────────────────────────────────────────────────────────────╯\n /help                      ctx ▰▰▰▰▱▱▱▱ 50%  cache 75%  50 tok/s  turn 500 tok\n"
        );
        assert_eq!(
            a.key(KeyEvent::from(KeyCode::Char('a'))),
            Some(Out::Reply(true))
        );
        assert_eq!(
            a.msg(Msg::Ask("allow bash ls?".into(), true)),
            Some(Out::Reply(true))
        );
        assert_eq!(
            a.msg(Msg::Ask("allow dangerous command: rm -rf x?".into(), false)),
            None
        );
        assert!(a.modal.is_some());
    }
    #[test]
    fn render_no_panic_various_sizes() {
        for (w, h) in [
            (1, 1),
            (30, 5),
            (59, 14),
            (60, 15),
            (80, 24),
            (120, 40),
            (200, 60),
            (300, 100),
        ] {
            let mut a = App::new(
                "qwen".into(),
                "llamacpp".into(),
                "reads".into(),
                1000,
                "mono",
                &help(std::path::Path::new("/nonexistent")),
            );
            a.msg(Msg::Step(Turn {
                prompt: 400,
                cached: 300,
                generated: 100,
                gen_tps: 50.0,
                secs: 1.0,
            }));
            let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            let _ = t.draw(|f| a.draw(f));
        }
    }
    #[test]
    fn slash_popup() {
        let mut a = app();
        a.key(KeyEvent::from(KeyCode::Char('/')));
        a.key(KeyEvent::from(KeyCode::Char('c')));
        let s = screen(&mut a, 80, 24).replace(env!("CARGO_PKG_VERSION"), "VERSION");
        assert_eq!(
            s,
            " zorvik                                                            qwen   reads\n\n\n   ▲ zorvik VERSION\n\n   model   qwen\n   context 1000\n   mode    reads (reads run, changes ask)\n\n   Try   explain how this project is laid out\n         /plan add input validation\n\n\n\n╭──────────────────────────────────────────────────────────────╮\n│ ▌/compact         summarize old turns into the ledger        │\n│  /clear           drop the conversation                      │\n│  /cost            token usage (also /stats)                  │\n│                                                        1/3   │\n╰──────────────────────────────────────────────────────────────╯\n╭──────────────────────────────────────────────────────────────────────────────╮\n│ › /c                                                                         │\n╰──────────────────────────────────────────────────────────────────────────────╯\n shift+enter newline        ctx ▰▰▰▰▱▱▱▱ 50%  cache 75%  50 tok/s  turn 500 tok\n"
        );
        a.key(KeyEvent::from(KeyCode::Down));
        a.key(KeyEvent::from(KeyCode::Tab));
        assert_eq!(a.input, "/clear");
    }

    #[test]
    fn long_command_keeps_keys_visible() {
        let mut a = app();
        a.msg(Msg::Ask(format!("allow bash {}?", "x".repeat(300)), true));
        let s = screen(&mut a, 40, 12);
        assert!(s.contains("y run once    n deny    a always     │"), "{s}");
        assert!(s.contains("more"), "{s}");
        a.key(KeyEvent::from(KeyCode::Down));
        let s = screen(&mut a, 40, 12);
        assert!(s.contains("y run once"), "{s}");
    }

    #[test]
    fn dangerous_has_no_always() {
        let mut a = app();
        a.msg(Msg::Ask("allow dangerous command: rm -rf /?".into(), false));
        let s = screen(&mut a, 80, 24);
        assert!(
            s.contains("Dangerous command") && !s.contains("always allow"),
            "{s}"
        );
    }

    #[test]
    fn paste_multiline_does_not_send() {
        let mut a = app();
        a.paste("a\r\nb");
        assert_eq!(a.input, "a\nb");
        assert_eq!(a.key(KeyEvent::from(KeyCode::Char('c'))), None);
        assert_eq!(a.input, "a\nbc");
    }

    #[test]
    fn paste_during_prompt_is_ignored() {
        let mut a = app();
        a.msg(Msg::Ask("allow bash ls?".into(), true));
        a.paste("y");
        assert!(a.modal.is_some());
        assert_eq!(a.input, "");
    }

    #[test]
    fn popup_scrolls_to_selection() {
        let mut a = app();
        a.key(KeyEvent::from(KeyCode::Char('/')));
        let n = a.popup().len();
        assert!(n >= 11);
        for _ in 0..10 {
            a.key(KeyEvent::from(KeyCode::Down));
        }
        let eleventh = a.popup()[10].0.split(' ').next().unwrap().to_string();
        let s = screen(&mut a, 80, 24);
        assert!(s.contains(&format!("▌{eleventh}")), "{s}");
        assert!(s.contains(&format!("11/{n}")), "{s}");
    }

    fn tool(a: &mut App, name: &str, args: Value, r: &str) {
        a.msg(Msg::Call(name.into(), args));
        a.msg(Msg::Result(r.into()));
    }

    fn state(a: &App) -> app::State {
        match a.items.last() {
            Some(Item::Tool { state, .. }) => *state,
            _ => panic!("no tool"),
        }
    }

    #[test]
    fn tool_states() {
        let mut a = app();
        a.msg(Msg::Call("read".into(), json!({"path": "a"})));
        assert_eq!(state(&a), app::State::Running);
        a.msg(Msg::Result("x\ny".into()));
        assert_eq!(state(&a), app::State::Ok);
        tool(
            &mut a,
            "bash",
            json!({"command": "false"}),
            "oops\n[exit 1]",
        );
        assert_eq!(state(&a), app::State::Failed);
        tool(&mut a, "bash", json!({"command": "true"}), "fine\n[exit 0]");
        assert_eq!(state(&a), app::State::Ok);
        tool(
            &mut a,
            "bash",
            json!({"command": "x"}),
            "error: user denied",
        );
        assert_eq!(state(&a), app::State::Denied);
        tool(
            &mut a,
            "bash",
            json!({"command": "x"}),
            "error: rm denied by config",
        );
        assert_eq!(state(&a), app::State::Denied);
        tool(
            &mut a,
            "bash",
            json!({"command": "x"}),
            "timeout after 120s",
        );
        assert_eq!(state(&a), app::State::Failed);
        tool(&mut a, "read", json!({"path": "x"}), "error: no such file");
        assert_eq!(state(&a), app::State::Failed);
        assert!(matches!(
            a.items.last(),
            Some(Item::Tool { open: true, .. })
        ));
    }

    fn rail_app() -> App {
        let mut a = app();
        a.key(KeyEvent::from(KeyCode::Char('f')));
        a.key(KeyEvent::from(KeyCode::Char('i')));
        a.key(KeyEvent::from(KeyCode::Char('x')));
        a.key(KeyEvent::from(KeyCode::Enter));
        a.msg(Msg::TurnStart(1));
        a.msg(Msg::Text("Looking.".into()));
        tool(&mut a, "read", json!({"path": "slug.py"}), "a\nb");
        tool(
            &mut a,
            "edit",
            json!({"path": "slug.py", "edits": [{"search": "a", "replace": "b"}]}),
            "ok",
        );
        tool(
            &mut a,
            "bash",
            json!({"command": "python3 -m unittest"}),
            "F\n[exit 1]",
        );
        a.msg(Msg::Text("Fixed.".into()));
        a.msg(Msg::TurnEnd(1, true));
        a.msg(Msg::Done);
        a
    }

    #[test]
    fn rail_snapshot() {
        let mut a = rail_app();
        let s = screen(&mut a, 80, 24);
        let top: String = s.lines().take(12).map(|l| format!("{l}\n")).collect();
        assert_eq!(
            top,
            " zorvik                                                            qwen   reads\n\n  1 │ fix\n    │\n    │ Looking.\n    │ ✓ read   slug.py                                                   2 lines\n    │ ✓ edit   slug.py                                                     +1 −1\n    │ ▾ ✗ bash   python3 -m unittest                                      exit 1\n    │     F\n    │     [exit 1]\n    │ Fixed.\n    └ edited, /undo 1\n"
        );
    }

    #[test]
    fn undo_marks_right_turn() {
        let mut a = rail_app();
        a.msg(Msg::User("second".into()));
        a.msg(Msg::TurnStart(2));
        a.msg(Msg::TurnEnd(2, true));
        a.msg(Msg::Undone(1));
        let s = screen(&mut a, 80, 24);
        assert!(s.contains("    └ undone\n"), "{s}");
        assert!(s.contains("    └ edited, /undo 2\n"), "{s}");
    }

    #[test]
    fn plan_steps_get_own_numbers() {
        let mut a = app();
        a.msg(Msg::User("/plan x".into()));
        a.msg(Msg::TurnStart(1));
        a.msg(Msg::Tasks(
            vec!["Read the parser".into(), "Write tests".into()],
            1,
        ));
        a.msg(Msg::TurnStart(2));
        let s = screen(&mut a, 80, 24);
        assert!(
            s.contains("  1 │ /plan x") && s.contains("  2 │ Write tests"),
            "{s}"
        );
    }

    #[test]
    fn layout_snapshots() {
        for (w, h, want) in [
            (
                120u16,
                30u16,
                " zorvik                                                                                                    qwen   reads\n\n  1 │ fix the failing slugify test\n    │\n    │ Fixed.\n    └ edited, /undo 1\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n╭──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮\n│ › Ask for a change, or type / for commands                                                                           │\n╰──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯\n /help                                                                                       ctx ▰▰▰▰▱▱▱▱ 50%  50 tok/s\n",
            ),
            (
                80,
                24,
                " zorvik                                                            qwen   reads\n\n  1 │ fix the failing slugify test\n    │\n    │ Fixed.\n    └ edited, /undo 1\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n╭──────────────────────────────────────────────────────────────────────────────╮\n│ › Ask for a change, or type / for commands                                   │\n╰──────────────────────────────────────────────────────────────────────────────╯\n /help                                               ctx ▰▰▰▰▱▱▱▱ 50%  50 tok/s\n",
            ),
            (
                40,
                15,
                " qwen\n 1│fix the failing slugify test\n  │\n  │Fixed.\n  └edited, /undo 1\n\n\n\n\n\n\n╭──────────────────────────────────────╮\n│ › Ask, or / for commands             │\n╰──────────────────────────────────────╯\n                                ctx 50%\n",
            ),
        ] {
            let mut a = app();
            a.msg(Msg::User("fix the failing slugify test".into()));
            a.msg(Msg::TurnStart(1));
            a.msg(Msg::Text("Fixed.".into()));
            a.msg(Msg::TurnEnd(1, true));
            a.msg(Msg::Done);
            assert_eq!(screen(&mut a, w, h), want);
        }
    }

    #[test]
    fn tiny_no_panic() {
        let mut a = app();
        let _ = screen(&mut a, 10, 5);
    }

    #[test]
    fn edit_middle_of_multibyte() {
        let mut a = app();
        for c in "héllo wörld".chars() {
            a.key(KeyEvent::from(KeyCode::Char(c)));
        }
        for _ in 0..6 {
            a.key(KeyEvent::from(KeyCode::Left));
        }
        a.key(KeyEvent::from(KeyCode::Backspace));
        a.key(KeyEvent::from(KeyCode::Char('ü')));
        assert_eq!(a.input, "héllü wörld");
        a.key(KeyEvent::from(KeyCode::Delete));
        assert_eq!(a.input, "héllüwörld");
        a.key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(a.input, "wörld");
        a.key(KeyEvent::from(KeyCode::End));
        a.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(a.input, "");
    }

    #[test]
    fn scroll_holds_during_streaming() {
        let mut a = app();
        a.msg(Msg::User("go".into()));
        a.msg(Msg::TurnStart(1));
        for i in 0..40 {
            a.msg(Msg::Text(format!("line {i}\n")));
        }
        let _ = screen(&mut a, 80, 24);
        a.key(KeyEvent::from(KeyCode::PageUp));
        let before = screen(&mut a, 80, 24);
        for i in 40..60 {
            a.msg(Msg::Text(format!("line {i}\n")));
        }
        let after = screen(&mut a, 80, 24);
        let top = |s: &str| s.lines().nth(2).unwrap_or("").to_string();
        assert_eq!(top(&before), top(&after));
        assert!(after.contains("↓ new output (end to jump)"));
        a.key(KeyEvent::from(KeyCode::End));
        assert!(!screen(&mut a, 80, 24).contains("new output"));
    }

    #[test]
    fn reasoning_collapses() {
        let mut a = app();
        a.msg(Msg::Think("pondering".into()));
        a.msg(Msg::Text("ok".into()));
        let s = screen(&mut a, 80, 24);
        assert!(s.contains("▸ thought for 0s") && !s.contains("pondering"));
        a.key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
        assert!(screen(&mut a, 80, 24).contains("pondering"));
    }

    #[test]
    fn wrap_cache_rewraps_on_change_and_resize() {
        let mut a = app();
        a.msg(Msg::Text("alpha beta gamma delta".into()));
        let w80 = a.lines(80).len();
        assert_eq!(a.wrap.borrow()[&0].1, 74);
        let w12 = a.lines(20).len();
        assert!(w12 > w80);
        a.msg(Msg::Text(" epsilon".into()));
        let rows = a.lines(20);
        assert!(rows.iter().any(|(l, _)| l.to_string().contains("epsilon")));
    }
}
