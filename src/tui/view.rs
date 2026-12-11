use super::*;

impl App {
    /// Chat as wrapped rows, each tagged with its item index if clicking it toggles a tool.
    pub fn lines(&self, w: usize) -> Vec<(Line<'static>, Option<usize>)> {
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
            let lines = empty_state(
                &self.model,
                self.ctx,
                &self.mode,
                chat.width as usize,
                self.palette.accent,
                self.palette.muted,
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
