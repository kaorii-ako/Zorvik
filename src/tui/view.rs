use super::*;

impl App {
    /// Chat as wrapped rows, each tagged with its item index if clicking it toggles a tool.
    pub fn lines(&self, w: usize) -> Vec<Row> {
        let th = self.theme;
        let narrow = self.narrow;
        let rw = if narrow { 3 } else { 6 };
        let iw = w.saturating_sub(rw).max(1);
        let spin = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][self.frame / 3 % 10];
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
                Item::Text(s) => markdown(&mut rows, s, iw, &th),
                Item::Think(s) => wrap(
                    &mut rows,
                    s.trim(),
                    th.dim().add_modifier(Modifier::ITALIC),
                    iw,
                    None,
                ),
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
                            _ => format!("{} lines", o.lines().count()),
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
        let input_h = (self.input.split('\n').count().clamp(1, 6) as u16 + 2).min(area.height);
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
        let [main, dock, input, status] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(dock_h),
            Constraint::Length(input_h),
            Constraint::Length(1),
        ])
        .areas(area);
        let (chat, side) = if self.cur < self.tasks.len() {
            let [c, s] =
                Layout::horizontal([Constraint::Min(20), Constraint::Length(34)]).areas(main);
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
                self.theme.accent,
                self.theme.muted,
            );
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
                        ("[x]", self.theme.ok)
                    } else if i == self.cur {
                        ("[>]", self.theme.warn)
                    } else {
                        ("[ ]", self.theme.muted)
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
        let start = all.len().saturating_sub(6);
        let shown = &all[start..];
        f.render_widget(
            Paragraph::new(shown.join("\n")).block(Block::bordered().title(title)),
            input,
        );
        if self.modal.is_none() {
            let before = &self.input[..self.caret.min(self.input.len())];
            let row = before.matches('\n').count().saturating_sub(start) as u16;
            let x = before.rsplit('\n').next().unwrap_or("").chars().count() as u16;
            f.set_cursor_position(Position::new(
                (input.x + 1 + x).min(input.right().saturating_sub(2)),
                input.y + 1 + row,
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
                keys.push(Span::raw(format!(" always allow {} this session", p.tool)));
            }
            lines.push(Line::from(keys));
            f.render_widget(Clear, dock);
            f.render_widget(Paragraph::new(lines).block(block), dock);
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
            Style::new().fg(self.theme.err)
        } else if used_pct >= 70 {
            Style::new().fg(self.theme.warn)
        } else {
            Style::new()
        };
        // Render base bar then overlay ctx-colored segment is complex; keep simple: color whole bar when hot.
        let bar_style = if used_pct >= 90 {
            Style::new().fg(self.theme.err)
        } else if used_pct >= 70 {
            Style::new().fg(self.theme.warn)
        } else {
            Style::new()
        };
        let _ = ctx_style; // reserved for future per-segment coloring
        f.render_widget(Paragraph::new(s).style(bar_style), status);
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
