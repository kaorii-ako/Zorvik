use super::*;

impl App {
    /// Chat as wrapped rows, each tagged with its item index if clicking it toggles a tool.
    pub fn lines(&self, w: usize) -> Vec<Row> {
        let th = self.theme;
        let narrow = self.narrow;
        let rw = if narrow { 3 } else { 6 };
        let iw = w.saturating_sub(rw).max(1);
        let spin = self.spin();
        let mut out: Vec<Row> = vec![];
        let mut in_turn = false;
        let rail = |th: &Theme| {
            Span::styled(
                if narrow {
                    "  │".to_string()
                } else {
                    "    │ ".to_string()
                },
                th.dim(),
            )
        };
        for (i, it) in self.items.iter().enumerate() {
            let mut rows: Vec<Row> = vec![];
            match it {
                Item::User { text, n } => {
                    if !out.is_empty() {
                        out.push((Line::default(), None));
                    }
                    in_turn = true;
                    let num = n.map_or(String::new(), |n| n.to_string());
                    let st = if n.is_some_and(|n| self.undone.contains(&n)) {
                        th.dim()
                    } else {
                        Style::new().fg(th.accent).add_modifier(Modifier::BOLD)
                    };
                    let head = if narrow {
                        format!("{num:>2}│")
                    } else {
                        format!("{num:>3} │ ")
                    };
                    for (j, l) in wrap_line(text, iw, 0).into_iter().enumerate() {
                        let lead = if j == 0 {
                            Span::styled(head.clone(), st)
                        } else {
                            rail(&th)
                        };
                        out.push((
                            Line::from(vec![
                                lead,
                                Span::styled(l, Style::new().add_modifier(Modifier::BOLD)),
                            ]),
                            None,
                        ));
                    }
                    out.push((Line::from(rail(&th)), None));
                    continue;
                }
                Item::End(n) => {
                    let txt = if self.undone.contains(n) {
                        "undone".to_string()
                    } else {
                        format!("edited, /undo {n}")
                    };
                    let pad = if narrow { "  └" } else { "    └ " };
                    out.push((Line::styled(format!("{pad}{txt}"), th.dim()), None));
                    in_turn = false;
                    continue;
                }
                Item::Text(s) => {
                    let mut c = self.wrap.borrow_mut();
                    match c.get(&i) {
                        Some((len, w, r)) if *len == s.len() && *w == iw => rows = r.clone(),
                        _ => {
                            markdown(&mut rows, s, iw, &th);
                            c.insert(i, (s.len(), iw, rows.clone()));
                        }
                    }
                }
                Item::Think {
                    text,
                    open,
                    start,
                    secs,
                } => {
                    let t = secs.unwrap_or_else(|| start.elapsed().as_secs());
                    let m = if *open { "▾" } else { "▸" };
                    rows.push((
                        Line::styled(format!("{m} thought for {t}s"), th.dim()),
                        Some(i),
                    ));
                    if *open {
                        wrap(
                            &mut rows,
                            text.trim(),
                            th.dim().add_modifier(Modifier::ITALIC),
                            iw,
                            None,
                        );
                    }
                }
                Item::Note(s) => wrap(&mut rows, s, th.dim(), iw, None),
                Item::Tool {
                    name,
                    summary,
                    diff,
                    out: o,
                    open,
                    state,
                } => {
                    let (mark, mc) = match state {
                        State::Running => (spin, th.warn),
                        State::Ok => ("✓", th.ok),
                        State::Failed => ("✗", th.err),
                        State::Denied => ("⊘", th.muted),
                    };
                    let adds = diff.iter().filter(|d| d.0 == Kind::Add).count();
                    let dels = diff.iter().filter(|d| d.0 == Kind::Del).count();
                    let meta = match state {
                        State::Running => String::new(),
                        State::Denied => "denied".into(),
                        _ if !diff.is_empty() && *state == State::Ok => format!("+{adds} −{dels}"),
                        _ => match exit_code(o) {
                            Some(c) if c != 0 => format!("exit {c}"),
                            _ if *state == State::Failed => "failed".into(),
                            _ => match o.lines().count() {
                                1 => "1 line".into(),
                                n => format!("{n} lines"),
                            },
                        },
                    };
                    let lead = if *open { "▾ " } else { "" };
                    let left = format!("{lead}{mark} {name:<6} ");
                    let room = iw.saturating_sub(width(&left) + width(&meta) + 2).max(1);
                    let sum = zorvik::style::truncate_mid(summary, room);
                    let gap = iw
                        .saturating_sub(width(&left) + width(&sum) + width(&meta))
                        .max(1);
                    rows.push((
                        Line::from(vec![
                            Span::raw(lead),
                            Span::styled(mark, Style::new().fg(mc)),
                            Span::raw(format!(" {name:<6} ")),
                            Span::raw(sum),
                            Span::raw(" ".repeat(gap)),
                            Span::styled(meta, th.dim()),
                        ]),
                        Some(i),
                    ));
                    if *open {
                        let mut body: Vec<(Style, String)> = vec![];
                        for (k, l) in diff {
                            match k {
                                Kind::File => {}
                                Kind::Add => body.push((Style::new().fg(th.ok), format!("+ {l}"))),
                                Kind::Del => body.push((Style::new().fg(th.err), format!("- {l}"))),
                            }
                        }
                        let ol: Vec<&str> = o.lines().collect();
                        let ol = if *state == State::Failed {
                            &ol[ol.len().saturating_sub(6)..]
                        } else if diff.is_empty() {
                            &ol[..]
                        } else {
                            &ol[..0]
                        };
                        body.extend(ol.iter().map(|l| (th.dim(), l.to_string())));
                        let cap = if self.full { usize::MAX } else { 40 };
                        let more = body.len().saturating_sub(cap);
                        for (st, l) in body.into_iter().take(cap) {
                            for r in hard_cut(&l, iw.saturating_sub(4).max(1)) {
                                rows.push((Line::styled(format!("    {r}"), st), Some(i)));
                            }
                        }
                        if more > 0 {
                            rows.push((
                                Line::styled(
                                    format!("    … {more} more lines (ctrl+o for all)"),
                                    th.dim(),
                                ),
                                Some(i),
                            ));
                        }
                    }
                }
            }
            for (l, tag) in rows {
                if in_turn {
                    let mut spans = vec![rail(&th)];
                    spans.extend(l.spans);
                    out.push((Line::from(spans).style(l.style), tag));
                } else {
                    out.push((l, tag));
                }
            }
        }
        out
    }

    pub fn draw(&mut self, f: &mut Frame) {
        self.narrow = f.area().width < 60;
        self.frame = self.frame.wrapping_add(1);
        let area = f.area();
        let (vis, crow, ccol) = soft_wrap(
            &self.input,
            self.caret,
            (area.width as usize).saturating_sub(6).max(1),
        );
        let input_h = (vis.len().clamp(1, 6) as u16 + 2).min(area.height);
        let prompt = self
            .modal
            .as_ref()
            .map(|(q, can)| prompt_parts(q, *can, &self.tasks));
        let body = prompt
            .as_ref()
            .map(|p| wrap_plain(&p.body, area.width.saturating_sub(4).max(1) as usize))
            .unwrap_or_default();
        let room = area.height.saturating_sub(input_h + 2);
        let dock_h = if prompt.is_some() {
            (body.len() as u16 + 4).min(room.max(area.height.saturating_sub(input_h + 1)))
        } else {
            0
        };
        let plan_on = self.cur < self.tasks.len();
        let wide = area.width >= 100;
        let [header, main, planline, dock, input, status] = Layout::vertical([
            Constraint::Length(1 + (area.height >= 20) as u16),
            Constraint::Min(0),
            Constraint::Length((plan_on && !wide) as u16),
            Constraint::Length(dock_h),
            Constraint::Length(input_h),
            Constraint::Length(1),
        ])
        .areas(area);
        let th = self.theme;
        f.render_widget(Paragraph::new(self.header(area.width as usize)), header);
        let (chat, side) = if plan_on && wide {
            let [c, s] =
                Layout::horizontal([Constraint::Min(1), Constraint::Length(34)]).areas(main);
            (c, Some(s))
        } else {
            (main, None)
        };

        self.chat = chat;
        if self.items.is_empty() && self.modal.is_none() {
            let lines = empty_state(
                &self.model,
                self.ctx,
                &self.mode,
                chat.width as usize,
                th.accent,
                th.muted,
            );
            let top = Rect {
                y: chat.y + 1.min(chat.height),
                height: chat.height.saturating_sub(1),
                ..chat
            };
            f.render_widget(Paragraph::new(lines), top);
            self.rows = vec![];
        } else {
            let mut rows = self.lines(chat.width.max(1) as usize);
            if self.busy
                && !matches!(
                    self.items.last(),
                    Some(Item::Tool {
                        state: State::Running,
                        ..
                    })
                )
                && self.modal.is_none()
            {
                let secs = self.since.map_or(0, |t| t.elapsed().as_secs());
                let rail = if self.narrow { "  │" } else { "    │ " };
                rows.push((
                    Line::from(vec![
                        Span::styled(rail, th.dim()),
                        Span::styled(self.spin(), Style::new().fg(th.warn)),
                        Span::styled(format!(" thinking  {secs}s"), th.dim()),
                    ]),
                    None,
                ));
            }
            let h = chat.height as usize;
            if self.scroll > 0 && rows.len() > self.total {
                self.scroll += rows.len() - self.total;
            }
            self.total = rows.len();
            self.scroll = self.scroll.min(rows.len().saturating_sub(h));
            if self.scroll == 0 {
                self.unseen = false;
            }
            let start = rows.len().saturating_sub(h + self.scroll);
            let shown = &rows[start..rows.len().min(start + h)];
            self.rows = shown.iter().map(|r| r.1).collect();
            let mut lines: Vec<Line> = shown.iter().map(|r| r.0.clone()).collect();
            if self.unseen
                && let Some(l) = lines.last_mut()
            {
                *l = Line::styled(
                    format!(
                        "{:>w$}",
                        "↓ new output (end to jump)",
                        w = chat.width as usize
                    ),
                    Style::new().fg(th.accent),
                );
            }
            f.render_widget(Paragraph::new(lines), chat);
        }

        if let Some(side) = side {
            let mut lines = vec![
                Line::from(vec![
                    Span::styled(" Plan", th.title()),
                    Span::styled(
                        format!("  {} of {}", self.cur + 1, self.tasks.len()),
                        th.dim(),
                    ),
                ]),
                Line::default(),
            ];
            for (i, t) in self.tasks.iter().enumerate() {
                let (m, st) = if i < self.cur {
                    ("✓", Style::new().fg(th.ok))
                } else if i == self.cur {
                    ("▸", Style::new().fg(th.warn))
                } else {
                    ("·", th.dim())
                };
                for (j, l) in wrap_line(t, 29, 0).into_iter().enumerate() {
                    let lead = if j == 0 {
                        format!(" {m} ")
                    } else {
                        "   ".into()
                    };
                    lines.push(Line::from(vec![Span::styled(lead, st), Span::raw(l)]));
                }
            }
            f.render_widget(Paragraph::new(lines), side);
        }
        if plan_on && !wide {
            let line = Line::from(vec![
                Span::styled(
                    format!(" Plan {}/{} ", self.cur + 1, self.tasks.len()),
                    th.dim(),
                ),
                Span::styled("▸ ", Style::new().fg(th.warn)),
                Span::raw(zorvik::style::truncate_mid(
                    &self.tasks[self.cur],
                    (area.width as usize).saturating_sub(14).max(4),
                )),
            ]);
            f.render_widget(Paragraph::new(line), planline);
        }

        let start = crow.saturating_sub(5);
        let shown: Vec<Line> = if self.input.is_empty() {
            vec![Line::from(vec![
                Span::styled("› ", Style::new().fg(th.accent)),
                Span::styled(
                    if area.width < 46 {
                        "Ask, or / for commands"
                    } else {
                        "Ask for a change, or type / for commands"
                    },
                    th.dim(),
                ),
            ])]
        } else {
            vis[start..vis.len().min(start + 6)]
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let lead = if i + start == 0 { "› " } else { "  " };
                    Line::from(vec![
                        Span::styled(lead, Style::new().fg(th.accent)),
                        Span::raw(l.to_string()),
                    ])
                })
                .collect()
        };
        f.render_widget(
            Paragraph::new(shown).block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(th.dim())
                    .padding(Padding::horizontal(1)),
            ),
            input,
        );
        if self.modal.is_none() {
            f.set_cursor_position(Position::new(
                (input.x + 4 + ccol as u16).min(input.right().saturating_sub(2)),
                input.y + 1 + (crow - start) as u16,
            ));
        }

        let pop = self.popup();
        if !pop.is_empty() && self.modal.is_none() {
            let n = pop.len();
            let rows = n.min(8);
            let ph = (rows + 3) as u16;
            let r = Rect::new(input.x, input.y.saturating_sub(ph), input.width.min(64), ph)
                .intersection(area);
            let sel = self.sel.min(n - 1);
            let top = (sel + 1).saturating_sub(rows);
            let mut lines: Vec<Line> = pop
                .iter()
                .enumerate()
                .skip(top)
                .take(rows)
                .map(|(i, (u, d, _))| {
                    let (m, st) = if i == sel {
                        (
                            "▌",
                            Style::new()
                                .fg(self.theme.accent)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else {
                        (" ", Style::new())
                    };
                    Line::from(vec![
                        Span::styled(format!("{m}{u:<17}"), st),
                        Span::styled(d.to_string(), Style::new().fg(self.theme.muted)),
                    ])
                })
                .collect();
            lines.push(
                Line::styled(
                    format!("{}/{n}  ", sel + 1),
                    Style::new().fg(self.theme.muted),
                )
                .right_aligned(),
            );
            f.render_widget(Clear, r);
            f.render_widget(
                Paragraph::new(lines).block(
                    Block::bordered()
                        .border_type(BorderType::Rounded)
                        .padding(Padding::horizontal(1)),
                ),
                r,
            );
        }

        if let Some(p) = &prompt {
            let bs = Style::new().fg(if p.danger {
                self.theme.err
            } else {
                self.theme.warn
            });
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(bs)
                .title(format!(" {} ", p.title))
                .padding(Padding::horizontal(1));
            let inner = block.inner(dock);
            let mut lines: Vec<Line> = vec![];
            if inner.height >= 3 {
                let avail = inner.height as usize - 2;
                if body.len() > avail {
                    let n = avail.saturating_sub(1);
                    self.pscroll = self.pscroll.min(body.len() - n);
                    lines.extend(
                        body[self.pscroll..self.pscroll + n]
                            .iter()
                            .map(|l| Line::raw(l.clone())),
                    );
                    lines.push(Line::styled(
                        format!("↓ {} more", body.len() - n - self.pscroll),
                        Style::new().fg(self.theme.muted),
                    ));
                } else {
                    lines.extend(body.iter().map(|l| Line::raw(l.clone())));
                }
                lines.push(Line::default());
            }
            let k = |c: &'static str| Span::styled(c, Style::new().add_modifier(Modifier::BOLD));
            let mut keys = vec![
                k("y"),
                Span::raw(" run once    "),
                k("n"),
                Span::raw(" deny"),
            ];
            if p.can {
                keys.push(Span::raw("    "));
                keys.push(k("a"));
                let long = format!(" always allow {} this session", p.tool);
                keys.push(Span::raw(if 24 + width(&long) <= inner.width as usize {
                    long
                } else {
                    " always".into()
                }));
            }
            lines.push(Line::from(keys));
            f.render_widget(Clear, dock);
            f.render_widget(Paragraph::new(lines).block(block), dock);
        }

        f.render_widget(Paragraph::new(self.status(area.width as usize)), status);
    }
}

pub struct Prompt {
    pub title: &'static str,
    pub body: String,
    pub danger: bool,
    pub can: bool,
    pub tool: String,
}

pub fn prompt_parts(q: &str, can: bool, tasks: &[String]) -> Prompt {
    let why = q.strip_prefix("allow ").unwrap_or(q).trim_end_matches('?');
    let tool = key(q).to_string();
    let (title, body, danger) = if q == "run this plan?" {
        (
            "Run this plan?",
            tasks
                .iter()
                .enumerate()
                .map(|(i, t)| format!("{}. {t}", i + 1))
                .collect::<Vec<_>>()
                .join("\n"),
            false,
        )
    } else if let Some(c) = why.strip_prefix("dangerous command: ") {
        ("Dangerous command", c.to_string(), true)
    } else if let Some(p) = why.strip_prefix("write outside project: ") {
        ("Write outside the project", p.to_string(), false)
    } else {
        let rest = why.split_once(' ').map_or("", |x| x.1).to_string();
        match tool.as_str() {
            "bash" => ("Run this command?", rest, false),
            "write" | "edit" | "patch" => ("Change this file?", rest, false),
            _ => ("Allow this tool?", why.to_string(), false),
        }
    };
    Prompt {
        title,
        body,
        danger,
        can: can && !danger,
        tool,
    }
}

impl App {
    pub fn spin(&self) -> &'static str {
        const S: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        S[self
            .since
            .map_or(0, |t| t.elapsed().as_millis() as usize / 100)
            % 10]
    }

    pub fn header(&self, w: usize) -> Line<'static> {
        let th = self.theme;
        let model = short_model(&self.model);
        if w < 60 {
            return Line::styled(
                format!(
                    " {}",
                    zorvik::style::truncate_mid(&model, w.saturating_sub(2).max(1))
                ),
                th.dim(),
            );
        }
        let right = format!("{model}   {} ", self.mode);
        let room = w.saturating_sub(width(&right) + 12).max(1);
        let cwd = zorvik::style::truncate_mid(&self.cwd, room);
        let gap = w.saturating_sub(9 + width(&cwd) + width(&right)).max(1);
        Line::from(vec![
            Span::styled(" zorvik", th.title()),
            Span::raw("  "),
            Span::styled(cwd, th.dim()),
            Span::raw(" ".repeat(gap)),
            Span::raw(format!("{model}   ")),
            Span::styled(format!("{} ", self.mode), Style::new().fg(th.accent)),
        ])
    }

    pub fn status(&self, w: usize) -> Line<'static> {
        let th = self.theme;
        let t = self.session.turns.last().copied().unwrap_or_default();
        let pct = ((t.prompt + t.generated) * 100 / self.ctx.max(1) as u64).min(100) as usize;
        let cc = if pct >= 90 {
            th.err
        } else if pct >= 70 {
            th.warn
        } else {
            th.muted
        };
        let hint = if self.busy {
            "esc stop"
        } else if !self.input.is_empty() {
            "shift+enter newline"
        } else {
            "/help"
        };
        let filled = (pct * 8).div_ceil(100).min(8);
        let bar = "▰".repeat(filled) + &"▱".repeat(8 - filled);
        let tail = if pct >= 90 { " /compact" } else { "" };
        let mut segs: Vec<(String, Style)> =
            vec![(format!("ctx {pct}%{tail}"), Style::new().fg(cc))];
        let l = self.session.last_turn();
        let opt = [
            (format!("ctx {bar} {pct}%{tail}"), true),
            (format!("cache {:.0}%", l.hit_pct()), l.prompt > 0),
            (format!("{:.0} tok/s", t.gen_tps), t.gen_tps > 0.0),
            (
                format!("turn {} tok", short_num(l.prompt + l.generated)),
                l.prompt > 0,
            ),
        ];
        let fits = |v: &[(String, Style)]| {
            1 + width(hint) + 2 + v.iter().map(|s| width(&s.0) + 2).sum::<usize>() <= w
        };
        if w >= 60 {
            for k in (1..=4).rev() {
                let mut v: Vec<(String, Style)> = vec![(opt[0].0.clone(), Style::new().fg(cc))];
                for (txt, on) in opt[1..k].iter() {
                    if *on {
                        v.push((txt.clone(), th.dim()));
                    }
                }
                if fits(&v) {
                    segs = v;
                    break;
                }
            }
        }
        let right: usize =
            segs.iter().map(|s| width(&s.0)).sum::<usize>() + 2 * segs.len().saturating_sub(1) + 1;
        let mut spans = vec![];
        if w >= 60 {
            spans.push(Span::styled(format!(" {hint}"), th.dim()));
            spans.push(Span::raw(
                " ".repeat(w.saturating_sub(1 + width(hint) + right).max(1)),
            ));
        } else {
            spans.push(Span::raw(" ".repeat(w.saturating_sub(right))));
        }
        for (i, (txt, st)) in segs.into_iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw("  "));
            }
            spans.push(Span::styled(txt, st));
        }
        Line::from(spans)
    }
}

/// Short model name for the header: basename without quant suffix.
pub fn short_model(m: &str) -> String {
    let base = m.rsplit('/').next().unwrap_or(m);
    base.split(':').next().unwrap_or(base).to_string()
}

pub fn mode_text(mode: &str) -> &'static str {
    match mode {
        "ask" => "everything asks",
        "auto" => "runs without asking, except dangerous calls",
        _ => "reads run, changes ask",
    }
}

pub fn empty_state(
    model: &str,
    ctx: u32,
    mode: &str,
    w: usize,
    accent: ratatui::style::Color,
    muted: ratatui::style::Color,
) -> Vec<Line<'static>> {
    let cut = |s: String| zorvik::style::truncate_mid(&s, w.saturating_sub(11).max(8));
    let row = |k: &str, v: String| {
        Line::from(vec![
            Span::styled(format!("   {k:<7} "), Style::new().fg(muted)),
            Span::raw(cut(v)),
        ])
    };
    vec![
        Line::from(vec![
            Span::styled("   ▲ ", Style::new().fg(accent)),
            Span::styled(
                format!("zorvik {}", env!("CARGO_PKG_VERSION")),
                Style::new().add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::default(),
        row("model", short_model(model)),
        row(
            "context",
            if ctx == 0 {
                "?".into()
            } else {
                ctx.to_string()
            },
        ),
        row("mode", format!("{mode} ({})", mode_text(mode))),
        Line::default(),
        Line::from(vec![
            Span::styled("   Try   ", Style::new().fg(muted)),
            Span::raw("explain how this project is laid out"),
        ]),
        Line::raw("         /plan add input validation"),
    ]
}

/// Input split into display rows of at most `w` columns: (rows, caret row, caret column).
pub fn soft_wrap(s: &str, caret: usize, w: usize) -> (Vec<String>, usize, usize) {
    let mut rows = vec![String::new()];
    let mut col = 0;
    let mut at = (0, 0);
    for (i, c) in s.char_indices() {
        if i == caret {
            at = (rows.len() - 1, col);
        }
        if c == '\n' {
            rows.push(String::new());
            col = 0;
            continue;
        }
        let cw = super::text::cw(c);
        if col + cw > w {
            rows.push(String::new());
            col = 0;
            if i == caret {
                at = (rows.len() - 1, 0);
            }
        }
        rows.last_mut().unwrap().push(c);
        col += cw;
    }
    if caret >= s.len() {
        if col >= w {
            rows.push(String::new());
            col = 0;
        }
        at = (rows.len() - 1, col);
    }
    (rows, at.0, at.1)
}

fn short_num(n: u64) -> String {
    if n >= 10_000 {
        format!("{}k", n / 1000)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}
