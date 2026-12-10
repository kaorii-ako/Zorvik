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
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use serde_json::Value;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};
use zorvik::agent::{Agent, Event};
use zorvik::chat::{CANCEL, Delta};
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
    Tool {
        name: String,
        summary: String,
        diff: String,
        out: String,
        open: bool,
    },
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
    backend: String,
    mode: String,
    ctx: u32,
    palette: zorvik::ui::theme::Palette,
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
    pub fn new(
        model: String,
        backend: String,
        mode: String,
        ctx: u32,
        theme: &str,
        help: &str,
    ) -> App {
        let cmds = help
            .lines()
            .map(|l| {
                l.split_once("  ")
                    .map_or((l.into(), String::new()), |(a, b)| (a.into(), b.into()))
            })
            .collect();
        let palette = zorvik::ui::theme::resolve(theme);
        App {
            items: vec![],
            input: String::new(),
            hist: vec![],
            hist_i: 0,
            modal: None,
            always: Default::default(),
            tasks: vec![],
            cur: 0,
            model,
            backend,
            mode,
            ctx,
            palette,
            session: Session::default(),
            busy: false,
            scroll: 0,
            sel: 0,
            frame: 0,
            cmds,
            rows: vec![],
            chat: Rect::default(),
            quit_at: None,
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
            Msg::Call(name, args) => self.items.push(Item::Tool {
                diff: diff(&name, &args),
                summary: summary(&args),
                name,
                out: String::new(),
                open: false,
            }),
            Msg::Result(r) => {
                if let Some(Item::Tool { out, .. }) = self
                    .items
                    .iter_mut()
                    .rev()
                    .find(|i| matches!(i, Item::Tool { .. }))
                {
                    *out = r;
                }
            }
            Msg::Step(t) => self.session.turns.push(t),
            Msg::Note(n) => self.items.push(Item::Note(n)),
            Msg::Ask(q, can) if can && self.always.contains(key(&q)) => {
                return Some(Out::Reply(true));
            }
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
        self.cmds
            .iter()
            .filter(|(u, _)| u.starts_with(&self.input))
            .map(|(u, d)| {
                let name = u.split(' ').next().unwrap_or(u);
                (
                    u.as_str(),
                    d.as_str(),
                    if u.contains(' ') {
                        format!("{name} ")
                    } else {
                        name.to_string()
                    },
                )
            })
            .collect()
    }

    pub fn key(&mut self, k: KeyEvent) -> Option<Out> {
        if k.kind == KeyEventKind::Release {
            return None;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            if self
                .quit_at
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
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
            KeyCode::Enter
                if k.modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
            {
                self.input.push('\n')
            }
            KeyCode::Tab if !pop.is_empty() => {
                self.input = pop[self.sel.min(pop.len() - 1)].2.clone()
            }
            KeyCode::Enter
                if !pop.is_empty() && pop[self.sel.min(pop.len() - 1)].2 != self.input =>
            {
                self.input = pop[self.sel.min(pop.len() - 1)].2.clone()
            }
            KeyCode::Enter if self.input.trim().is_empty() => {
                if let Some(Item::Tool { open, .. }) = self
                    .items
                    .iter_mut()
                    .rev()
                    .find(|i| matches!(i, Item::Tool { .. }))
                {
                    *open = !*open;
                }
            }
            KeyCode::Enter if self.busy => {
                self.items.push(Item::Note("busy, Esc interrupts".into()))
            }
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
            MouseEventKind::Down(MouseButton::Left)
                if self.chat.contains(Position::new(m.column, m.row)) =>
            {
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
                    wrap(
                        &mut out,
                        &format!("› {s}"),
                        Style::new().add_modifier(Modifier::BOLD),
                        w,
                        None,
                    );
                }
                Item::Text(s) => {
                    let mut code = false;
                    for l in s.lines() {
                        if l.trim_start().starts_with("```") {
                            code = !code;
                            wrap(&mut out, l, dim, w, None);
                        } else {
                            wrap(
                                &mut out,
                                l,
                                if code {
                                    Style::new().fg(Color::Yellow)
                                } else {
                                    Style::new()
                                },
                                w,
                                None,
                            );
                        }
                    }
                }
                Item::Think(s) => wrap(
                    &mut out,
                    s.trim(),
                    dim.add_modifier(Modifier::ITALIC),
                    w,
                    None,
                ),
                Item::Note(s) => wrap(&mut out, &format!("-- {s}"), dim, w, None),
                Item::Tool {
                    name,
                    summary,
                    diff,
                    out: o,
                    open,
                } => {
                    let n = o.lines().count();
                    let head = Line::from(vec![
                        Span::styled(
                            format!("{} ● {name} ", if *open { "▾" } else { "▸" }),
                            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(summary.clone()),
                        Span::styled(format!("  ({n} lines)"), dim),
                    ]);
                    out.push((head, Some(i)));
                    if *open {
                        for l in diff.lines() {
                            let c = if l.starts_with("---") || l.starts_with("+++") {
                                Color::Cyan
                            } else if l.starts_with('-') {
                                Color::Red
                            } else {
                                Color::Green
                            };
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
        let area = f.area();
        if area.width < 60 || area.height < 15 {
            f.render_widget(
                ratatui::widgets::Paragraph::new("terminal too small (need at least 60x15)"),
                area,
            );
            return;
        }
        let input_h = self.input.split('\n').count().clamp(1, 6) as u16 + 2;
        let [main, input, status] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(input_h),
            Constraint::Length(1),
        ])
        .areas(f.area());
        let (chat, side) = if self.cur < self.tasks.len() {
            let [c, s] =
                Layout::horizontal([Constraint::Min(20), Constraint::Length(34)]).areas(main);
            (c, Some(s))
        } else {
            (main, None)
        };

        self.chat = chat;
        if self.items.is_empty() && self.modal.is_none() {
            // Empty-state screen.
            let mut lines: Vec<Line<'static>> = vec![];
            let short = short_model(&self.model);
            let backend = backend_label(&self.backend);
            lines.push(Line::styled(
                format!(
                    "zorvik v{} · {} · {} · mode: {}",
                    env!("CARGO_PKG_VERSION"),
                    short,
                    backend,
                    self.mode
                ),
                Style::new().add_modifier(Modifier::BOLD),
            ));
            lines.push(Line::default());
            lines.push(Line::styled(
                "Try:",
                Style::new()
                    .fg(self.palette.accent)
                    .add_modifier(Modifier::BOLD),
            ));
            let prompts = example_prompts();
            for (i, p) in prompts.iter().enumerate() {
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("  {}. ", i + 1),
                        Style::new().fg(self.palette.muted),
                    ),
                    Span::raw(p.clone()),
                ]));
            }
            lines.push(Line::default());
            lines.push(Line::styled(
                "Enter send · Shift+Enter newline · / commands · Esc stop",
                Style::new().fg(self.palette.muted),
            ));
            // git repo note
            if !is_git_repo() {
                lines.push(Line::styled(
                    "not a git repository: undo history still works, repo map is limited",
                    Style::new().fg(self.palette.warn),
                ));
            }
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chat);
            self.rows = vec![];
        } else {
            let rows = self.lines(chat.width.max(1) as usize);
            let h = chat.height as usize;
            self.scroll = self.scroll.min(rows.len().saturating_sub(h));
            let start = rows.len().saturating_sub(h + self.scroll);
            let shown = &rows[start..rows.len().min(start + h)];
            self.rows = shown.iter().map(|r| r.1).collect();
            f.render_widget(
                Paragraph::new(shown.iter().map(|r| r.0.clone()).collect::<Vec<_>>()),
                chat,
            );
        }

        if let Some(side) = side {
            let lines: Vec<Line> = self
                .tasks
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let (m, c) = if i < self.cur {
                        ("[x]", Color::Green)
                    } else if i == self.cur {
                        ("[>]", Color::Yellow)
                    } else {
                        ("[ ]", Color::Reset)
                    };
                    Line::styled(format!("{m} {}. {s}", i + 1), Style::new().fg(c))
                })
                .collect();
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .block(Block::bordered().title(" plan ")),
                side,
            );
        }

        let title = if self.busy {
            " working, Esc interrupts "
        } else {
            " Ask anything, or / for commands "
        };
        let all: Vec<&str> = self.input.split('\n').collect();
        let shown = &all[all.len().saturating_sub(6)..];
        f.render_widget(
            Paragraph::new(shown.join("\n")).block(Block::bordered().title(title)),
            input,
        );
        if self.modal.is_none() {
            let x = shown.last().map_or(0, |l| l.chars().count()) as u16;
            f.set_cursor_position(Position::new(
                (input.x + 1 + x).min(input.right().saturating_sub(2)),
                input.y + shown.len() as u16,
            ));
        }

        let pop = self.popup();
        if !pop.is_empty() {
            let ph = (pop.len().min(8) + 2) as u16;
            let r = Rect::new(input.x, input.y.saturating_sub(ph), input.width.min(64), ph);
            let sel = self.sel.min(pop.len() - 1);
            let lines: Vec<Line> = pop
                .iter()
                .enumerate()
                .take(8)
                .map(|(i, (u, d, _))| {
                    let st = if i == sel {
                        Style::new().add_modifier(Modifier::REVERSED)
                    } else {
                        Style::new()
                    };
                    Line::from(vec![
                        Span::styled(format!("{u:<16}"), st.fg(Color::Cyan)),
                        Span::styled(format!(" {d}"), st),
                    ])
                })
                .collect();
            f.render_widget(Clear, r);
            f.render_widget(Paragraph::new(lines).block(Block::bordered()), r);
        }

        if let Some((q, can)) = &self.modal {
            let a = f.area();
            let w = a.width.saturating_sub(4).min(72);
            let r = Rect::new(a.x + (a.width - w) / 2, a.y + 1, w, 5);
            let keys = if *can {
                "[y]es  [n]o  [a]lways"
            } else {
                "[y]es  [n]o"
            };
            f.render_widget(Clear, r);
            f.render_widget(
                Paragraph::new(vec![
                    Line::raw(q.clone()),
                    Line::default(),
                    Line::styled(keys, Style::new().add_modifier(Modifier::BOLD)),
                ])
                .wrap(Wrap { trim: false })
                .block(
                    Block::bordered()
                        .title(" permission ")
                        .border_style(Style::new().fg(Color::Yellow)),
                ),
                r,
            );
        }

        let t = self.session.turns.last().copied().unwrap_or_default();
        let tot = self.session.total();
        let used_tokens = t.prompt + t.generated;
        let used_pct = (used_tokens * 100 / self.ctx.max(1) as u64) as u8;
        let plan = if self.cur < self.tasks.len() {
            " +plan"
        } else {
            ""
        };
        let prefix = if self.busy {
            const SPIN: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
            format!(" {} ", SPIN[self.frame % SPIN.len()])
        } else {
            " ".to_string()
        };
        let state = if self.modal.is_some() {
            "waiting for permission".to_string()
        } else if self.busy {
            // running tool if last item is an unfinished tool
            let running = self.items.iter().rev().find_map(|it| match it {
                Item::Tool { name, out, .. } if out.is_empty() => Some(format!("running {}", name)),
                _ => None,
            });
            running.unwrap_or_else(|| "thinking".to_string())
        } else {
            "ready".to_string()
        };
        let short = short_model(&self.model);
        let mut parts: Vec<String> = vec![
            format!("{}{}", prefix, short),
            format!("{}{}", self.mode, plan),
            state.to_string(),
        ];
        if used_tokens > 0 {
            parts.push(format!("ctx {}/{} ({}%)", used_tokens, self.ctx, used_pct));
        }
        if t.cached > 0 {
            parts.push(format!("cached {:.0}%", t.hit_pct()));
        }
        if self.busy || t.gen_tps > 0.0 {
            parts.push(format!("{:.1} tok/s", t.gen_tps));
        }
        if tot.prompt > 0 || tot.generated > 0 {
            parts.push(format!("session {} in / {} out", tot.prompt, tot.generated));
        }
        let s = parts.join(" │ ");
        let ctx_style = if used_pct >= 90 {
            Style::new().bg(self.palette.status_bg).fg(self.palette.err)
        } else if used_pct >= 70 {
            Style::new()
                .bg(self.palette.status_bg)
                .fg(self.palette.warn)
        } else {
            Style::new()
                .bg(self.palette.status_bg)
                .fg(self.palette.status_fg)
        };
        // Render base bar then overlay ctx-colored segment is complex; keep simple: color whole bar when hot.
        let bar_style = if used_pct >= 90 {
            Style::new().bg(self.palette.status_bg).fg(self.palette.err)
        } else if used_pct >= 70 {
            Style::new()
                .bg(self.palette.status_bg)
                .fg(self.palette.warn)
        } else {
            Style::new()
                .bg(self.palette.status_bg)
                .fg(self.palette.status_fg)
        };
        let _ = ctx_style; // reserved for future per-segment coloring
        f.render_widget(Paragraph::new(s).style(bar_style), status);
    }
}

/// Short model name for the header: basename without quant suffix.
fn short_model(m: &str) -> String {
    let base = m.rsplit('/').next().unwrap_or(m);
    base.split(':').next().unwrap_or(base).to_string()
}

/// Human label for the backend.
fn backend_label(b: &str) -> &'static str {
    match b {
        "llamacpp" => "local llama.cpp",
        "ollama" => "ollama",
        "openai" => "remote",
        _ => "unknown",
    }
}

/// Example prompts tailored to the detected project type.
fn example_prompts() -> Vec<String> {
    vec![
        "explain this repo".into(),
        "find and fix failing tests".into(),
        "/plan add a feature".into(),
    ]
}

/// Whether cwd is inside a git repository.
fn is_git_repo() -> bool {
    std::env::current_dir()
        .map(|d| d.join(".git").exists())
        .unwrap_or(false)
}

/// "allow bash cargo test?" -> "bash": what "always" remembers.
fn key(q: &str) -> &str {
    q.split(' ').nth(1).unwrap_or("")
}

/// Hard-wrap one text block at `w` chars. shortcut: counts chars, so wide (CJK/emoji) chars overflow; use unicode-width if that shows.
fn wrap(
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
    let mut app = App::new(
        srv.model.clone(),
        agent.cfg.backend.clone(),
        agent.cfg.mode.clone(),
        srv.ctx,
        &agent.cfg.theme,
        &help(agent.root),
    );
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
        let mut term = ratatui::init();
        let mut out = std::io::stdout();
        let kitty = terminal::supports_keyboard_enhancement().unwrap_or(false);
        let _ = execute!(out, event::EnableMouseCapture);
        if kitty {
            // Lets Shift+Enter arrive as its own key (else it is plain Enter; Alt+Enter works everywhere).
            let _ = execute!(
                out,
                event::PushKeyboardEnhancementFlags(
                    event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                )
            );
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
                    ratatui::restore();
                    let _ = execute!(std::io::stdout(), event::DisableMouseCapture);
                    println!();
                    let global = zorvik::config::config_dir().join("config.toml");
                    match crate::onboard::run(&global) {
                        Ok(()) => println!("setup complete; restart zorvik to use the new config"),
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

// ---------------------------------------------------------------------------
// Startup screen (SHIP_PLAN P4): model download + load with a visible stage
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
        let h = s.spawn(|| zorvik::server::start_ex(cfg, &cancel, &notify));
        boot_screen(&mut term_init(), &rx, &cancel, cwd)?;
        h.join()
            .map_err(|_| "startup thread panicked".to_string())?
    })?;
    ratatui::restore();
    Ok(r)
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
    let mark = |on: bool, done: bool| -> (&'static str, Style) {
        if done {
            ("✓ ", Style::new().green())
        } else if on {
            ("▸ ", Style::new().cyan())
        } else {
            ("· ", Style::new().dark_gray())
        }
    };
    let (dl_mark, dl_style) = mark(
        stage == Some("download"),
        matches!(stage, Some("load") | Some("ready")),
    );
    let (ld_mark, ld_style) = mark(stage == Some("load"), stage == Some("ready"));
    let mut lines = vec![
        Line::from(vec![
            Span::styled(
                "zorvik",
                Style::new()
                    .fg(Color::Rgb(143, 156, 243))
                    .add_modifier(Modifier::BOLD),
            ),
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
            Style::new().dark_gray(),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "First run only. The model is cached for next time.      ctrl+c cancel",
        Style::new().dark_gray(),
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
            "\n› hi\nFix:\n```rust\nlet x = 1;\n```\n▾ ● edit a.rs  (1 lines)\n  --- a.rs\n  -x = 0\n  +x = 1\n  ok\n\n\n\n\n\n\n\n\n\n┌ Ask anything, or / for commands ─────────────────────────────────────────────┐\n│                                                                              │\n└──────────────────────────────────────────────────────────────────────────────┘\n qwen │ reads │ ready │ ctx 500/1000 (50%) │ cached 75% │ 50.0 tok/s │ session 4\n"
        );
    }
    #[test]
    fn permission_modal() {
        let mut a = app();
        assert_eq!(a.msg(Msg::Ask("allow bash cargo test?".into(), true)), None);
        let s = screen(&mut a, 80, 24);
        assert_eq!(
            s,
            "\n    ┌ permission ──────────────────────────────────────────────────────────┐\n    │allow bash cargo test?                                                │\n    │                                                                      │\n    │[y]es  [n]o  [a]lways                                                 │\n    └──────────────────────────────────────────────────────────────────────┘\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n┌ Ask anything, or / for commands ─────────────────────────────────────────────┐\n│                                                                              │\n└──────────────────────────────────────────────────────────────────────────────┘\n qwen │ reads │ waiting for permission │ ctx 500/1000 (50%) │ cached 75% │ 50.0\n"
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
        let s = screen(&mut a, 80, 24);
        assert_eq!(
            s,
            "zorvik v0.1.2 · qwen · local llama.cpp · mode: reads\n\nTry:\n  1. explain this repo\n  2. find and fix failing tests\n  3. /plan add a feature\n\nEnter send · Shift+Enter newline · / commands · Esc stop\n\n\n\n\n\n\n\n┌──────────────────────────────────────────────────────────────┐\n│/compact         summarize old turns into the ledger          │\n│/clear           drop the conversation                        │\n│/cost            token usage (also /stats)                    │\n└──────────────────────────────────────────────────────────────┘\n┌ Ask anything, or / for commands ─────────────────────────────────────────────┐\n│/c                                                                            │\n└──────────────────────────────────────────────────────────────────────────────┘\n qwen │ reads │ ready │ ctx 500/1000 (50%) │ cached 75% │ 50.0 tok/s │ session 4\n"
        );
        a.key(KeyEvent::from(KeyCode::Down));
        a.key(KeyEvent::from(KeyCode::Tab));
        assert_eq!(a.input, "/clear");
    }
}
