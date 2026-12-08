//! Full-screen TUI (default on a terminal). The agent runs on a worker thread through the same `command` dispatch
//! as --plain; this side only renders its events and sends input lines, permission replies and Esc.
use super::{command, help, summary, Ui};
use ratatui::crossterm::event::{self, Event as Term, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::crossterm::{execute, terminal};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use ratatui::Frame;
use serde_json::Value;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};
use zorvik::agent::{Agent, Event};
use zorvik::chat::{Delta, CANCEL};
use zorvik::meter::{Session, Turn};

/// Worker -> UI.
pub enum Msg {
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

pub enum Item {
    User(String),
    Text(String),
    Think(String),
    Tool { name: String, summary: String, diff: String, out: String, open: bool },
    Note(String),
}

pub struct App {
    pub items: Vec<Item>,
    pub input: String,
    hist: Vec<String>,
    hist_i: usize,
    pub modal: Option<(String, bool)>,
    /// Tool names the user answered "always" for (this session).
    always: std::collections::HashSet<String>,
    pub tasks: Vec<String>,
    pub cur: usize,
    model: String,
    mode: String,
    ctx: u32,
    pub session: Session,
    pub busy: bool,
    /// Rows scrolled up from the bottom.
    scroll: usize,
    sel: usize,
    /// Frame counter for spinner animation.
    frame: usize,
    /// (usage, description) for the slash popup, from /help.
    cmds: Vec<(String, String)>,
    /// Item index of each visible chat row, for clicks.
    rows: Vec<Option<usize>>,
    chat: Rect,
    quit_at: Option<Instant>,
}

impl App {
    pub fn new(model: String, mode: String, ctx: u32, help: &str) -> App {
        let cmds = help.lines().map(|l| l.split_once("  ").map_or((l.into(), String::new()), |(a, b)| (a.into(), b.into()))).collect();
        App {
            items: vec![], input: String::new(), hist: vec![], hist_i: 0, modal: None, always: Default::default(), tasks: vec![], cur: 0,
            model, mode, ctx, session: Session::default(), busy: false, scroll: 0, sel: 0, frame: 0, cmds, rows: vec![], chat: Rect::default(), quit_at: None,
        }
    }

    /// Apply a worker message. Returns an immediate reply for asks already answered "always".
    pub fn msg(&mut self, m: Msg) -> Option<Out> {
        match m {
            Msg::Text(s) => match self.items.last_mut() {
                Some(Item::Text(t)) => t.push_str(&s),
                _ => self.items.push(Item::Text(s)),
            },
            Msg::Think(s) => match self.items.last_mut() {
                Some(Item::Think(t)) => t.push_str(&s),
                _ => self.items.push(Item::Think(s)),
            },
            Msg::Call(name, args) => self.items.push(Item::Tool { diff: diff(&name, &args), summary: summary(&args), name, out: String::new(), open: false }),
            Msg::Result(r) => {
                if let Some(Item::Tool { out, .. }) = self.items.iter_mut().rev().find(|i| matches!(i, Item::Tool { .. })) {
                    *out = r;
                }
            }
            Msg::Step(t) => self.session.turns.push(t),
            Msg::Note(n) => self.items.push(Item::Note(n)),
            Msg::Ask(q, can) if can && self.always.contains(key(&q)) => return Some(Out::Reply(true)),
            Msg::Ask(q, can) => self.modal = Some((q, can)),
            Msg::Tasks(t, c) => (self.tasks, self.cur) = (t, c),
            Msg::Done => self.busy = false,
            Msg::SuspendSetup => {}
        }
        None
    }

    /// Slash commands matching the input: (usage, description, completion).
    fn popup(&self) -> Vec<(&str, &str, String)> {
        if !self.input.starts_with('/') || self.input.contains([' ', '\n']) {
            return vec![];
        }
        self.cmds.iter().filter(|(u, _)| u.starts_with(&self.input)).map(|(u, d)| {
            let name = u.split(' ').next().unwrap_or(u);
            (u.as_str(), d.as_str(), if u.contains(' ') { format!("{name} ") } else { name.to_string() })
        }).collect()
    }

    pub fn key(&mut self, k: KeyEvent) -> Option<Out> {
        if k.kind == KeyEventKind::Release {
            return None;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            if self.quit_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                return Some(Out::Quit);
            }
            self.quit_at = Some(Instant::now());
            self.items.push(Item::Note("Ctrl+C again to quit".into()));
            return None;
        }
        if let Some((q, can)) = &self.modal {
            let r = match k.code {
                KeyCode::Char('y') => true,
                KeyCode::Char('a') if *can => {
                    self.always.insert(key(q).to_string());
                    true
                }
                KeyCode::Char('n') | KeyCode::Esc => false,
                _ => return None,
            };
            self.modal = None;
            return Some(Out::Reply(r));
        }
        let pop = self.popup();
        match k.code {
            KeyCode::Esc if self.busy => return Some(Out::Cancel),
            KeyCode::Esc => self.input.clear(),
            KeyCode::Enter if k.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) => self.input.push('\n'),
            KeyCode::Tab if !pop.is_empty() => self.input = pop[self.sel.min(pop.len() - 1)].2.clone(),
            KeyCode::Enter if !pop.is_empty() && pop[self.sel.min(pop.len() - 1)].2 != self.input => {
                self.input = pop[self.sel.min(pop.len() - 1)].2.clone()
            }
            KeyCode::Enter if self.input.trim().is_empty() => {
                if let Some(Item::Tool { open, .. }) = self.items.iter_mut().rev().find(|i| matches!(i, Item::Tool { .. })) {
                    *open = !*open;
                }
            }
            KeyCode::Enter if self.busy => self.items.push(Item::Note("busy, Esc interrupts".into())),
            KeyCode::Enter => {
                let line = std::mem::take(&mut self.input);
                self.hist.push(line.clone());
                self.hist_i = self.hist.len();
                self.items.push(Item::User(line.clone()));
                (self.busy, self.scroll) = (true, 0);
                return Some(Out::Send(line));
            }
            KeyCode::Up if !pop.is_empty() => self.sel = self.sel.saturating_sub(1),
            KeyCode::Down if !pop.is_empty() => self.sel = (self.sel + 1).min(pop.len() - 1),
            KeyCode::Up if self.hist_i > 0 => {
                self.hist_i -= 1;
                self.input = self.hist[self.hist_i].clone();
            }
            KeyCode::Down if self.hist_i < self.hist.len() => {
                self.hist_i += 1;
                self.input = self.hist.get(self.hist_i).cloned().unwrap_or_default();
            }
            KeyCode::PageUp => self.scroll += 10,
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(10),
            // shortcut: edits at the end of the input only (no cursor movement); add a cursor if editing mid-text matters.
            KeyCode::Backspace => drop(self.input.pop()),
            KeyCode::Char(c) if !ctrl => {
                self.input.push(c);
                self.sel = 0;
            }
            _ => {}
        }
        None
    }

    pub fn mouse(&mut self, m: MouseEvent) {
        match m.kind {
            MouseEventKind::ScrollUp => self.scroll += 3,
            MouseEventKind::ScrollDown => self.scroll = self.scroll.saturating_sub(3),
            MouseEventKind::Down(MouseButton::Left) if self.chat.contains(Position::new(m.column, m.row)) => {
                if let Some(Some(i)) = self.rows.get((m.row - self.chat.y) as usize)
                    && let Some(Item::Tool { open, .. }) = self.items.get_mut(*i)
                {
                    *open = !*open;
                }
            }
            _ => {}
        }
    }

    /// Chat as wrapped rows, each tagged with its item index if clicking it toggles a tool.
    fn lines(&self, w: usize) -> Vec<(Line<'static>, Option<usize>)> {
        let mut out = vec![];
        let dim = Style::new().fg(Color::DarkGray);
        for (i, it) in self.items.iter().enumerate() {
            match it {
                Item::User(s) => {
                    out.push((Line::default(), None));
                    wrap(&mut out, &format!("› {s}"), Style::new().add_modifier(Modifier::BOLD), w, None);
                }
                Item::Text(s) => {
                    let mut code = false;
                    for l in s.lines() {
                        if l.trim_start().starts_with("```") {
                            code = !code;
                            wrap(&mut out, l, dim, w, None);
                        } else {
                            wrap(&mut out, l, if code { Style::new().fg(Color::Yellow) } else { Style::new() }, w, None);
                        }
                    }
                }
                Item::Think(s) => wrap(&mut out, s.trim(), dim.add_modifier(Modifier::ITALIC), w, None),
                Item::Note(s) => wrap(&mut out, &format!("-- {s}"), dim, w, None),
                Item::Tool { name, summary, diff, out: o, open } => {
                    let n = o.lines().count();
                    let head = Line::from(vec![
                        Span::styled(format!("{} ● {name} ", if *open { "▾" } else { "▸" }), Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
                        Span::raw(summary.clone()),
                        Span::styled(format!("  ({n} lines)"), dim),
                    ]);
                    out.push((head, Some(i)));
                    if *open {
                        for l in diff.lines() {
                            let c = if l.starts_with("---") || l.starts_with("+++") { Color::Cyan } else if l.starts_with('-') { Color::Red } else { Color::Green };
                            wrap(&mut out, &format!("  {l}"), Style::new().fg(c), w, Some(i));
                        }
                        for l in o.lines() {
                            wrap(&mut out, &format!("  {l}"), dim, w, Some(i));
                        }
                    }
                }
            }
        }
        out
    }

    pub fn draw(&mut self, f: &mut Frame) {
        self.frame = self.frame.wrapping_add(1);
        let input_h = self.input.split('\n').count().clamp(1, 6) as u16 + 2;
        let [main, input, status] = Layout::vertical([Constraint::Min(1), Constraint::Length(input_h), Constraint::Length(1)]).areas(f.area());
        let (chat, side) = if self.cur < self.tasks.len() {
            let [c, s] = Layout::horizontal([Constraint::Min(20), Constraint::Length(34)]).areas(main);
            (c, Some(s))
        } else {
            (main, None)
        };

        let rows = self.lines(chat.width.max(1) as usize);
        let h = chat.height as usize;
        self.scroll = self.scroll.min(rows.len().saturating_sub(h));
        let start = rows.len().saturating_sub(h + self.scroll);
        let shown = &rows[start..rows.len().min(start + h)];
        self.rows = shown.iter().map(|r| r.1).collect();
        self.chat = chat;
        f.render_widget(Paragraph::new(shown.iter().map(|r| r.0.clone()).collect::<Vec<_>>()), chat);

        if let Some(side) = side {
            let lines: Vec<Line> = self.tasks.iter().enumerate().map(|(i, s)| {
                let (m, c) = if i < self.cur { ("[x]", Color::Green) } else if i == self.cur { ("[>]", Color::Yellow) } else { ("[ ]", Color::Reset) };
                Line::styled(format!("{m} {}. {s}", i + 1), Style::new().fg(c))
            }).collect();
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(Block::bordered().title(" plan ")), side);
        }

        let title = if self.busy { " working, Esc interrupts " } else { " Enter send · Shift+Enter newline · /help " };
        let all: Vec<&str> = self.input.split('\n').collect();
        let shown = &all[all.len().saturating_sub(6)..];
        f.render_widget(Paragraph::new(shown.join("\n")).block(Block::bordered().title(title)), input);
        if self.modal.is_none() {
            let x = shown.last().map_or(0, |l| l.chars().count()) as u16;
            f.set_cursor_position(Position::new((input.x + 1 + x).min(input.right().saturating_sub(2)), input.y + shown.len() as u16));
        }

        let pop = self.popup();
        if !pop.is_empty() {
            let ph = (pop.len().min(8) + 2) as u16;
            let r = Rect::new(input.x, input.y.saturating_sub(ph), input.width.min(64), ph);
            let sel = self.sel.min(pop.len() - 1);
            let lines: Vec<Line> = pop.iter().enumerate().take(8).map(|(i, (u, d, _))| {
                let st = if i == sel { Style::new().add_modifier(Modifier::REVERSED) } else { Style::new() };
                Line::from(vec![Span::styled(format!("{u:<16}"), st.fg(Color::Cyan)), Span::styled(format!(" {d}"), st)])
            }).collect();
            f.render_widget(Clear, r);
            f.render_widget(Paragraph::new(lines).block(Block::bordered()), r);
        }

        if let Some((q, can)) = &self.modal {
            let a = f.area();
            let w = a.width.saturating_sub(4).min(72);
            let r = Rect::new(a.x + (a.width - w) / 2, a.y + 1, w, 5);
            let keys = if *can { "[y]es  [n]o  [a]lways" } else { "[y]es  [n]o" };
            f.render_widget(Clear, r);
            f.render_widget(
                Paragraph::new(vec![Line::raw(q.clone()), Line::default(), Line::styled(keys, Style::new().add_modifier(Modifier::BOLD))])
                    .wrap(Wrap { trim: false })
                    .block(Block::bordered().title(" permission ").border_style(Style::new().fg(Color::Yellow))),
                r,
            );
        }

        let t = self.session.turns.last().copied().unwrap_or_default();
        let tot = self.session.total();
        let used = (t.prompt + t.generated) * 100 / self.ctx.max(1) as u64;
        let plan = if self.cur < self.tasks.len() { " +plan" } else { "" };
        let prefix = if self.busy {
            const SPIN: &[char] = &['⠋','⠙','⠹','⠸','⠼','⠴','⠦','⠧','⠇','⠏'];
            format!(" {} ", SPIN[self.frame % SPIN.len()])
        } else { " ".to_string() };
        let s = format!(
            "{}{} │ {}{plan} │ ctx {used}% │ cached {:.0}% │ {:.1} tok/s │ session {} in / {} out",
            prefix, self.model, self.mode, t.hit_pct(), t.gen_tps, tot.prompt, tot.generated
        );
        f.render_widget(Paragraph::new(s).style(Style::new().bg(Color::DarkGray).fg(Color::White)), status);
    }
}

/// "allow bash cargo test?" -> "bash": what "always" remembers.
fn key(q: &str) -> &str {
    q.split(' ').nth(1).unwrap_or("")
}

/// Hard-wrap one text block at `w` chars. shortcut: counts chars, so wide (CJK/emoji) chars overflow; use unicode-width if that shows.
fn wrap(out: &mut Vec<(Line<'static>, Option<usize>)>, text: &str, st: Style, w: usize, tag: Option<usize>) {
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
fn diff(name: &str, a: &Value) -> String {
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
        "patch" => a["files"].as_array().into_iter().flatten().map(|f| edits(&f["path"], &f["edits"])).collect(),
        "write" => format!("+++ {}\n", a["path"].as_str().unwrap_or("")) + &a["content"].as_str().unwrap_or("").lines().map(|l| format!("+{l}\n")).collect::<String>(),
        _ => String::new(),
    }
}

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
}

pub fn run(agent: &mut Agent, srv: &zorvik::server::Server) -> Result<(), String> {
    let mut app = App::new(srv.model.clone(), agent.cfg.mode.clone(), srv.ctx, &help(agent.root));
    app.items.push(Item::Text(format!(
        "╭─ Zorvik ─────────────────────────────╮\n│  Model: {:<28}│\n│  Mode:  {:<28}│\n│  Ctx:   {:<28}│\n╰──────────────────────────────────────╯\n\nTips: Enter send · Shift+Enter newline · Esc interrupts\n      /help commands · /setup configure · /models search HF",
        srv.model, agent.cfg.mode, srv.ctx
    )));
    let (tx, rx) = channel();
    let (in_tx, in_rx) = channel::<String>();
    let (rep_tx, rep_rx) = channel();
    let (setup_tx, setup_rx) = channel::<()>();
    std::thread::scope(|s| {
        s.spawn(move || {
            let ltx = tx.clone();
            let mut ui = Bridge { tx, rx: rep_rx, log: Box::new(move |s: &str| drop(ltx.send(Msg::Note(s.into())))) };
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
        let mut term = ratatui::init();
        let mut out = std::io::stdout();
        let kitty = terminal::supports_keyboard_enhancement().unwrap_or(false);
        let _ = execute!(out, event::EnableMouseCapture);
        if kitty {
            // Lets Shift+Enter arrive as its own key (else it is plain Enter; Alt+Enter works everywhere).
            let _ = execute!(out, event::PushKeyboardEnhancementFlags(event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES));
        }
        let r = ui_loop(&mut term, &mut app, rx, in_tx, rep_tx, setup_tx);
        // Stop a running stream so the worker (joined at scope end) returns.
        CANCEL.store(true, Ordering::Relaxed);
        if kitty {
            let _ = execute!(out, event::PopKeyboardEnhancementFlags);
        }
        let _ = execute!(out, event::DisableMouseCapture);
        ratatui::restore();
        r
    })
}

fn ui_loop(term: &mut ratatui::DefaultTerminal, app: &mut App, rx: Receiver<Msg>, in_tx: Sender<String>, rep: Sender<bool>, setup_tx: Sender<()>) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    loop {
        let mut todo = vec![];
        loop {
            match rx.try_recv() {
                Ok(Msg::SuspendSetup) => {
                    ratatui::restore();
                    let _ = execute!(std::io::stdout(), event::DisableMouseCapture);
                    println!();
                    let global = zorvik::config::config_dir().join("config.toml");
                    match crate::onboard::run(&global) {
                        Ok(()) => println!("{}", "setup complete; restart zorvik to use the new config"),
                        Err(err) => println!("setup error: {err}"),
                    }
                    *term = ratatui::init();
                    let _ = execute!(std::io::stdout(), event::EnableMouseCapture);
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

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use serde_json::json;
    fn screen(app: &mut App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| app.draw(f)).unwrap();
        let b = t.backend().buffer();
        (0..h).map(|y| (0..w).map(|x| b[(x, y)].symbol()).collect::<String>().trim_end().to_string() + "\n").collect()
    }
    fn app() -> App {
        let mut a = App::new("qwen".into(), "reads".into(), 1000, &help(std::path::Path::new("/nonexistent")));
        a.msg(Msg::Step(Turn { prompt: 400, cached: 300, generated: 100, gen_tps: 50.0, secs: 1.0 }));
        a
    }
    #[test] fn chat_with_tool_call() { let mut a=app(); a.key(KeyEvent::from(KeyCode::Char('h'))); a.key(KeyEvent::from(KeyCode::Char('i'))); assert_eq!(a.key(KeyEvent::from(KeyCode::Enter)), Some(Out::Send("hi".into()))); a.msg(Msg::Text("Fix:\n```rust\nlet x = 1;\n```".into())); a.msg(Msg::Call("edit".into(), json!({"path":"a.rs","edits":[{"search":"x = 0","replace":"x = 1"}]}))); a.msg(Msg::Result("ok".into())); a.msg(Msg::Done); a.key(KeyEvent::from(KeyCode::Enter)); let s=screen(&mut a,60,14); assert_eq!(s, "› hi\nFix:\n```rust\nlet x = 1;\n```\n▾ ● edit a.rs  (1 lines)\n  --- a.rs\n  -x = 0\n  +x = 1\n  ok\n┌ Enter send · Shift+Enter newline · /help ────────────────┐\n│                                                          │\n└──────────────────────────────────────────────────────────┘\n qwen │ reads │ ctx 50% │ cached 75% │ 50.0 tok/s │ session\n"); }
    #[test] fn permission_modal() { let mut a=app(); assert_eq!(a.msg(Msg::Ask("allow bash cargo test?".into(), true)), None); let s=screen(&mut a,40,10); assert_eq!(s, "\n  ┌ permission ──────────────────────┐\n  │allow bash cargo test?            │\n  │                                  │\n  │[y]es  [n]o  [a]lways             │\n  └──────────────────────────────────┘\n┌ Enter send · Shift+Enter newline · /h┐\n│                                      │\n└──────────────────────────────────────┘\n qwen │ reads │ ctx 50% │ cached 75% │ 5\n"); assert_eq!(a.key(KeyEvent::from(KeyCode::Char('a'))), Some(Out::Reply(true))); assert_eq!(a.msg(Msg::Ask("allow bash ls?".into(), true)), Some(Out::Reply(true))); assert_eq!(a.msg(Msg::Ask("allow dangerous command: rm -rf x?".into(), false)), None); assert!(a.modal.is_some()); }
    #[test] fn slash_popup() { let mut a=app(); a.key(KeyEvent::from(KeyCode::Char('/'))); a.key(KeyEvent::from(KeyCode::Char('c'))); let s=screen(&mut a,50,10); assert_eq!(s, "\n┌────────────────────────────────────────────────┐\n│/compact         summarize old turns into the le│\n│/clear           drop the conversation          │\n│/cost            token usage (also /stats)      │\n└────────────────────────────────────────────────┘\n┌ Enter send · Shift+Enter newline · /help ──────┐\n│/c                                              │\n└────────────────────────────────────────────────┘\n qwen │ reads │ ctx 50% │ cached 75% │ 50.0 tok/s\n"); a.key(KeyEvent::from(KeyCode::Down)); a.key(KeyEvent::from(KeyCode::Tab)); assert_eq!(a.input, "/clear"); }
}
