use super::*;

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
    pub hist: Vec<String>,
    pub hist_i: usize,
    pub modal: Option<(String, bool)>,
    /// Tool names the user answered "always" for (this session).
    pub always: std::collections::HashSet<String>,
    pub tasks: Vec<String>,
    pub cur: usize,
    pub model: String,
    pub mode: String,
    pub ctx: u32,
    pub palette: zorvik::ui::theme::Palette,
    pub session: Session,
    pub busy: bool,
    /// Rows scrolled up from the bottom.
    pub scroll: usize,
    pub sel: usize,
    /// Frame counter for spinner animation.
    pub frame: usize,
    /// (usage, description) for the slash popup, from /help.
    pub cmds: Vec<(String, String)>,
    /// Item index of each visible chat row, for clicks.
    pub rows: Vec<Option<usize>>,
    pub chat: Rect,
    pub quit_at: Option<Instant>,
}

impl App {
    pub fn new(
        model: String,
        _backend: String,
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
            Msg::User(u) => {
                self.busy = true;
                self.items.push(Item::User(u));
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
    pub fn popup(&self) -> Vec<(&str, &str, String)> {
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
}
