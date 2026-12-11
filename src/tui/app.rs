use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Running,
    Ok,
    Failed,
    Denied,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    File,
    Add,
    Del,
}

pub fn classify(r: &str) -> State {
    let t = r.trim_end();
    if r.starts_with("error: user denied") || r.contains("denied by config") {
        State::Denied
    } else if r.starts_with("error:")
        || r.starts_with("timeout after")
        || exit_code(t).is_some_and(|c| c != 0)
    {
        State::Failed
    } else {
        State::Ok
    }
}

pub fn exit_code(r: &str) -> Option<i64> {
    r.trim_end()
        .rsplit('\n')
        .next()?
        .strip_prefix("[exit ")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

pub enum Item {
    User {
        text: String,
        n: Option<usize>,
    },
    End(usize),
    Text(String),
    Think {
        text: String,
        open: bool,
        start: Instant,
        secs: Option<u64>,
    },
    Tool {
        name: String,
        summary: String,
        diff: Vec<(Kind, String)>,
        out: String,
        open: bool,
        state: State,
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
    pub theme: Theme,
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
    pub caret: usize,
    pub pscroll: usize,
    pub undone: std::collections::HashSet<usize>,
    pub full: bool,
    pub narrow: bool,
    pub wrap: std::cell::RefCell<std::collections::HashMap<usize, WrapEntry>>,
    pub cwd: String,
    pub since: Option<Instant>,
    pub unseen: bool,
    pub total: usize,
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
            theme: Theme::from_config(theme),
            session: Session::default(),
            busy: false,
            scroll: 0,
            sel: 0,
            frame: 0,
            cmds,
            rows: vec![],
            chat: Rect::default(),
            quit_at: None,
            caret: 0,
            pscroll: 0,
            undone: Default::default(),
            full: false,
            narrow: false,
            wrap: Default::default(),
            cwd: String::new(),
            since: None,
            unseen: false,
            total: 0,
        }
    }

    /// Apply a worker message. Returns an immediate reply for asks already answered "always".
    pub fn msg(&mut self, m: Msg) -> Option<Out> {
        if !matches!(m, Msg::Think(_))
            && let Some(Item::Think { start, secs, .. }) = self.items.last_mut()
            && secs.is_none()
        {
            *secs = Some(start.elapsed().as_secs());
        }
        if self.scroll > 0 {
            self.unseen = true;
        }
        match m {
            Msg::Text(s) => match self.items.last_mut() {
                Some(Item::Text(t)) => t.push_str(&s),
                _ => self.items.push(Item::Text(s)),
            },
            Msg::Think(s) => match self.items.last_mut() {
                Some(Item::Think { text, .. }) => text.push_str(&s),
                _ => self.items.push(Item::Think {
                    text: s,
                    open: false,
                    start: Instant::now(),
                    secs: None,
                }),
            },
            Msg::Call(name, args) => self.items.push(Item::Tool {
                diff: diff(&name, &args),
                summary: summary(&args),
                name,
                out: String::new(),
                open: false,
                state: State::Running,
            }),
            Msg::Result(r) => {
                if let Some(Item::Tool {
                    out, state, open, ..
                }) = self
                    .items
                    .iter_mut()
                    .rev()
                    .find(|i| matches!(i, Item::Tool { .. }))
                {
                    *state = classify(&r);
                    *open |= *state == State::Failed;
                    *out = sanitize(&r);
                }
            }
            Msg::User(u) => {
                self.busy = true;
                self.since = Some(Instant::now());
                self.items.push(Item::User { text: u, n: None });
            }
            Msg::TurnStart(k) => {
                self.session.start_turn();
                let step = self.tasks.get(self.cur).cloned();
                match self.items.iter_mut().rev().find_map(|i| match i {
                    Item::User { n, .. } => Some(n),
                    _ => None,
                }) {
                    Some(n) if n.is_none() => *n = Some(k),
                    _ => self.items.push(Item::User {
                        text: step.unwrap_or_default(),
                        n: Some(k),
                    }),
                }
            }
            Msg::TurnEnd(k, edited) => {
                if edited {
                    self.items.push(Item::End(k))
                }
            }
            Msg::Undone(k) => drop(self.undone.insert(k)),
            Msg::Step(t) => self.session.turns.push(t),
            Msg::Note(n) => self.items.push(Item::Note(n)),
            Msg::Ask(q, can) if can && self.always.contains(key(&q)) => {
                return Some(Out::Reply(true));
            }
            Msg::Ask(q, can) => {
                self.pscroll = 0;
                self.modal = Some((q, can));
            }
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
                KeyCode::Up => {
                    self.pscroll = self.pscroll.saturating_sub(1);
                    return None;
                }
                KeyCode::Down => {
                    self.pscroll += 1;
                    return None;
                }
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
        if ctrl && k.code == KeyCode::Char('t') {
            if let Some(Item::Think { open, .. }) = self
                .items
                .iter_mut()
                .rev()
                .find(|i| matches!(i, Item::Think { .. }))
            {
                *open = !*open;
            }
            return None;
        }
        if ctrl {
            match k.code {
                KeyCode::Char('a') => self.caret = self.line_start(),
                KeyCode::Char('e') => self.caret = self.line_end(),
                KeyCode::Char('u') => {
                    let a = self.line_start();
                    self.input.replace_range(a..self.caret, "");
                    self.caret = a;
                }
                KeyCode::Char('w') => {
                    let b = &self.input[..self.caret];
                    let t = b.trim_end_matches(' ');
                    let a = t.rfind([' ', '\n']).map_or(0, |i| i + 1);
                    self.input.replace_range(a..self.caret, "");
                    self.caret = a;
                }
                _ => {}
            }
        }
        if ctrl && k.code == KeyCode::Char('o') {
            self.full = self
                .items
                .iter()
                .any(|i| matches!(i, Item::Tool { open: false, .. }));
            for i in &mut self.items {
                if let Item::Tool { open, .. } = i {
                    *open = self.full;
                }
            }
            return None;
        }
        let pop = self.popup();
        match k.code {
            KeyCode::Esc if self.busy => return Some(Out::Cancel),
            KeyCode::Esc => self.set_input(String::new()),
            KeyCode::Enter
                if k.modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
            {
                self.insert("\n")
            }
            KeyCode::Tab if !pop.is_empty() => {
                self.set_input(pop[self.sel.min(pop.len() - 1)].2.clone())
            }
            KeyCode::Enter
                if !pop.is_empty() && pop[self.sel.min(pop.len() - 1)].2 != self.input =>
            {
                self.set_input(pop[self.sel.min(pop.len() - 1)].2.clone())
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
                self.caret = 0;
                self.hist.push(line.clone());
                self.hist_i = self.hist.len();
                self.items.push(Item::User {
                    text: line.clone(),
                    n: None,
                });
                (self.busy, self.scroll) = (true, 0);
                self.since = Some(Instant::now());
                return Some(Out::Send(line));
            }
            KeyCode::Up if !pop.is_empty() => self.sel = self.sel.saturating_sub(1),
            KeyCode::Down if !pop.is_empty() => self.sel = (self.sel + 1).min(pop.len() - 1),
            KeyCode::Up if self.input[..self.caret].contains('\n') => self.vmove(false),
            KeyCode::Down if self.input[self.caret..].contains('\n') => self.vmove(true),
            KeyCode::Up if self.hist_i > 0 => {
                self.hist_i -= 1;
                self.set_input(self.hist[self.hist_i].clone());
            }
            KeyCode::Down if self.hist_i < self.hist.len() => {
                self.hist_i += 1;
                self.set_input(self.hist.get(self.hist_i).cloned().unwrap_or_default());
            }
            KeyCode::PageUp => self.scroll += 10,
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_sub(10);
                self.unseen &= self.scroll > 0;
            }
            KeyCode::Left => {
                if let Some(c) = self.input[..self.caret].chars().next_back() {
                    self.caret -= c.len_utf8();
                }
            }
            KeyCode::Right => {
                if let Some(c) = self.input[self.caret..].chars().next() {
                    self.caret += c.len_utf8();
                }
            }
            KeyCode::Home => self.caret = self.line_start(),
            KeyCode::End if self.input.is_empty() => (self.scroll, self.unseen) = (0, false),
            KeyCode::End => self.caret = self.line_end(),
            KeyCode::Delete => {
                if self.caret < self.input.len() {
                    self.input.remove(self.caret);
                }
            }
            KeyCode::Backspace => {
                if let Some(c) = self.input[..self.caret].chars().next_back() {
                    self.caret -= c.len_utf8();
                    self.input.remove(self.caret);
                }
            }
            KeyCode::Char(c) if !ctrl => {
                self.insert(c.encode_utf8(&mut [0; 4]));
                self.sel = 0;
            }
            _ => {}
        }
        None
    }

    fn line_start(&self) -> usize {
        self.input[..self.caret].rfind('\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self) -> usize {
        self.input[self.caret..]
            .find('\n')
            .map_or(self.input.len(), |i| self.caret + i)
    }

    fn vmove(&mut self, down: bool) {
        let col = self.input[self.line_start()..self.caret].chars().count();
        let start = if down {
            self.line_end() + 1
        } else {
            self.input[..self.line_start() - 1]
                .rfind('\n')
                .map_or(0, |i| i + 1)
        };
        let line = self.input[start..].split('\n').next().unwrap_or("");
        self.caret = start + line.char_indices().nth(col).map_or(line.len(), |(i, _)| i);
    }

    pub fn set_input(&mut self, s: String) {
        self.input = s;
        self.caret = self.input.len();
    }

    pub fn insert(&mut self, s: &str) {
        self.input.insert_str(self.caret, s);
        self.caret += s.len();
    }

    pub fn paste(&mut self, s: &str) {
        if self.modal.is_none() {
            self.insert(&s.replace("\r\n", "\n").replace('\r', "\n"));
            self.sel = 0;
        }
    }

    pub fn mouse(&mut self, m: MouseEvent) {
        match m.kind {
            MouseEventKind::ScrollUp => self.scroll += 3,
            MouseEventKind::ScrollDown => {
                self.scroll = self.scroll.saturating_sub(3);
                self.unseen &= self.scroll > 0;
            }
            MouseEventKind::Down(MouseButton::Left)
                if self.chat.contains(Position::new(m.column, m.row)) =>
            {
                if let Some(Some(i)) = self.rows.get((m.row - self.chat.y) as usize)
                    && let Some(Item::Tool { open, .. } | Item::Think { open, .. }) =
                        self.items.get_mut(*i)
                {
                    *open = !*open;
                }
            }
            _ => {}
        }
    }
}
