use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Tabs, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, OverlayState};
use crate::model::{Focus, StatusLevel, Tab};
use crate::view::{DetailRow, ItemLine, TabView, Tone, build_tab_view, help_lines};

pub fn draw(frame: &mut Frame<'_>, app: &App) {
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Min(12),
            Constraint::Length(2),
        ])
        .split(frame.area());

    render_header(frame, root[0], app);
    render_tabs(frame, root[1], app.active_tab);
    render_body(frame, root[2], app);
    render_footer(frame, root[3], app);

    if app.show_help {
        render_help(frame);
    }
    if app.overlay.is_some() {
        render_overlay(frame, app);
    }
}

fn render_header(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let mut spans = vec![
        Span::styled(
            " CVR TUI ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Rgb(144, 196, 125))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {} ", app.snapshot.workspace.source.label()),
            Style::default()
                .fg(Color::Rgb(120, 170, 215))
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            if app.snapshot.controller.online {
                "online"
            } else {
                "offline"
            },
            tone_style(if app.snapshot.controller.online {
                Tone::Good
            } else {
                Tone::Warn
            }),
        ),
    ];

    if let Some(version) = &app.snapshot.controller.version {
        spans.push(Span::raw("  "));
        spans.push(Span::styled(
            version.clone(),
            Style::default().fg(Color::Rgb(214, 183, 95)),
        ));
    }

    spans.push(Span::raw("  "));
    spans.push(Span::styled(
        current_profile_label(app),
        Style::default().fg(Color::Rgb(211, 216, 222)),
    ));

    spans.push(Span::raw("  "));
    spans.push(Span::styled(
        app.snapshot.collected_at.format("%H:%M:%S").to_string(),
        Style::default().fg(Color::Rgb(150, 154, 157)),
    ));

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_tabs(frame: &mut Frame<'_>, area: Rect, active_tab: Tab) {
    let compact = area.width < 92;
    let titles = Tab::ALL
        .iter()
        .map(|tab| Line::from(tab_title(*tab, compact)))
        .collect::<Vec<_>>();

    let tabs = Tabs::new(titles)
        .select(active_tab.index())
        .block(Block::default().borders(Borders::ALL).title("Navigation"))
        .style(Style::default().fg(Color::Rgb(154, 160, 166)))
        .highlight_style(
            Style::default()
                .fg(Color::Rgb(144, 196, 125))
                .add_modifier(Modifier::BOLD),
        )
        .divider(" ");

    frame.render_widget(tabs, area);
}

fn render_body(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let view = {
        let selection = app.selection();
        build_tab_view(&app.snapshot, app.active_tab, selection.primary, selection.secondary)
    };

    let (left_width, center_width) = pane_widths(area, &view);
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(left_width),
            Constraint::Length(center_width),
            Constraint::Min(28),
        ])
        .split(area);

    let selection = app.selection();
    render_list(
        frame,
        columns[0],
        &view.left_title,
        &view.left_items,
        Some(selection.primary),
        pane_style(if app.focus == Focus::Primary {
            PaneState::Active
        } else if view.center_interactive {
            PaneState::Parent
        } else {
            PaneState::Normal
        }),
        true,
    );

    render_list(
        frame,
        columns[1],
        &view.center_title,
        &view.center_items,
        if view.center_interactive {
            Some(selection.secondary)
        } else {
            None
        },
        pane_style(if app.focus == Focus::Secondary && view.center_interactive {
            PaneState::Active
        } else {
            PaneState::Normal
        }),
        view.center_interactive,
    );

    render_detail(frame, columns[2], &view);
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    let status_line = if let Some(text) = app.status_text() {
        Line::from(vec![
            Span::styled(
                " status ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Rgb(144, 196, 125))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                text.to_string(),
                status_style(app.status_level().unwrap_or(StatusLevel::Info)),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled(
                " workspace ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Rgb(144, 196, 125))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                app.snapshot.workspace.home_dir.display().to_string(),
                Style::default().fg(Color::Rgb(154, 160, 166)),
            ),
        ])
    };

    let hotkeys = footer_hotkeys(area.width);

    frame.render_widget(Paragraph::new(status_line), rows[0]);
    frame.render_widget(Paragraph::new(hotkeys), rows[1]);
}

fn render_list(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    items: &[ItemLine],
    selected: Option<usize>,
    border_style: Style,
    interactive: bool,
) {
    let rows = items
        .iter()
        .map(|item| {
            let label = truncate(item.label.as_str(), area.width.saturating_sub(8) as usize);
            let meta = truncate(item.meta.as_str(), area.width.saturating_sub(8) as usize);
            let line = if item.meta.is_empty() {
                Line::from(vec![Span::styled(label, tone_style(item.label_tone))])
            } else {
                Line::from(vec![
                    Span::styled(label, tone_style(item.label_tone)),
                    Span::raw("  "),
                    Span::styled(meta, tone_style(item.meta_tone)),
                ])
            };
            ListItem::new(line)
        })
        .collect::<Vec<_>>();

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .title(title);
    let list = List::new(rows).block(block).highlight_symbol("› ").highlight_style(
        Style::default()
            .fg(Color::Rgb(244, 244, 240))
            .bg(Color::Rgb(45, 67, 54))
            .add_modifier(Modifier::BOLD),
    );

    let mut state = ListState::default();
    if interactive {
        state.select(selected);
        frame.render_stateful_widget(list, area, &mut state);
    } else {
        frame.render_widget(list, area);
    }
}

fn render_detail(frame: &mut Frame<'_>, area: Rect, view: &TabView) {
    let mut lines = Vec::new();
    for DetailRow { label, value, tone } in &view.right_rows {
        lines.push(Line::from(vec![
            Span::styled(
                format!("{label:<12}"),
                Style::default()
                    .fg(Color::Rgb(108, 168, 196))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(value.clone(), tone_style(*tone)),
        ]));
    }

    if !view.right_notes.is_empty() {
        if !lines.is_empty() {
            lines.push(Line::raw(""));
        }
        for note in &view.right_notes {
            lines.push(Line::from(Span::styled(
                truncate(note, (area.width.saturating_sub(4)) as usize),
                Style::default().fg(Color::Rgb(154, 160, 166)),
            )));
        }
    }

    let paragraph = Paragraph::new(lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(pane_style(PaneState::Normal))
                .title(view.right_title.as_str()),
        )
        .wrap(Wrap { trim: false });

    frame.render_widget(paragraph, area);
}

fn render_help(frame: &mut Frame<'_>) {
    let popup = centered_rect(68, 58, frame.area());
    frame.render_widget(Clear, popup);

    let lines = help_lines()
        .into_iter()
        .map(|line| Line::from(Span::styled(line, Style::default().fg(Color::Rgb(211, 216, 222)))))
        .collect::<Vec<_>>();

    let help = Paragraph::new(lines)
        .block(
            Block::default()
                .title("Help")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Rgb(144, 196, 125))),
        )
        .wrap(Wrap { trim: false });

    frame.render_widget(help, popup);
}

fn render_overlay(frame: &mut Frame<'_>, app: &App) {
    let Some(overlay) = app.overlay.as_ref() else {
        return;
    };

    let popup = centered_rect(70, 32, frame.area());
    frame.render_widget(Clear, popup);

    let (title, lines) = match overlay {
        OverlayState::Confirm { title, message, .. } => (
            title.as_str(),
            vec![
                Line::from(Span::styled(
                    message.clone(),
                    Style::default().fg(Color::Rgb(211, 216, 222)),
                )),
                Line::raw(""),
                Line::from(vec![
                    hotkey("y", "confirm"),
                    Span::raw("  "),
                    hotkey("n", "cancel"),
                    Span::raw("  "),
                    hotkey("esc", "close"),
                ]),
            ],
        ),
        OverlayState::Input {
            title, prompt, value, ..
        } => (
            title.as_str(),
            vec![
                Line::from(Span::styled(
                    prompt.clone(),
                    Style::default().fg(Color::Rgb(154, 160, 166)),
                )),
                Line::raw(""),
                Line::from(vec![
                    Span::styled("> ", Style::default().fg(Color::Rgb(108, 168, 196))),
                    Span::styled(
                        if value.is_empty() {
                            "(type here)".to_string()
                        } else {
                            value.clone()
                        },
                        Style::default()
                            .fg(if value.is_empty() {
                                Color::Rgb(99, 107, 115)
                            } else {
                                Color::Rgb(211, 216, 222)
                            })
                            .add_modifier(if value.is_empty() {
                                Modifier::ITALIC
                            } else {
                                Modifier::empty()
                            }),
                    ),
                ]),
                Line::raw(""),
                Line::from(vec![
                    hotkey("enter", "submit"),
                    Span::raw("  "),
                    hotkey("esc", "cancel"),
                ]),
            ],
        ),
    };

    let paragraph = Paragraph::new(lines)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Rgb(144, 196, 125))),
        )
        .wrap(Wrap { trim: false });

    frame.render_widget(paragraph, popup);
}

fn current_profile_label(app: &App) -> String {
    app.snapshot
        .profiles
        .items
        .iter()
        .find(|item| app.snapshot.profiles.current.as_deref() == Some(item.uid.as_str()))
        .and_then(|item| item.name.clone())
        .unwrap_or_else(|| "-".to_string())
}

#[derive(Clone, Copy)]
enum PaneState {
    Active,
    Parent,
    Normal,
}

fn pane_style(state: PaneState) -> Style {
    match state {
        PaneState::Active => Style::default()
            .fg(Color::Rgb(144, 196, 125))
            .add_modifier(Modifier::BOLD),
        PaneState::Parent => Style::default()
            .fg(Color::Rgb(108, 168, 196))
            .add_modifier(Modifier::BOLD),
        PaneState::Normal => Style::default().fg(Color::Rgb(99, 107, 115)),
    }
}

fn tone_style(tone: Tone) -> Style {
    match tone {
        Tone::Neutral => Style::default().fg(Color::Rgb(211, 216, 222)),
        Tone::Accent => Style::default()
            .fg(Color::Rgb(108, 168, 196))
            .add_modifier(Modifier::BOLD),
        Tone::Good => Style::default()
            .fg(Color::Rgb(144, 196, 125))
            .add_modifier(Modifier::BOLD),
        Tone::Warn => Style::default()
            .fg(Color::Rgb(214, 183, 95))
            .add_modifier(Modifier::BOLD),
        Tone::Error => Style::default()
            .fg(Color::Rgb(219, 108, 94))
            .add_modifier(Modifier::BOLD),
        Tone::Muted => Style::default().fg(Color::Rgb(154, 160, 166)),
    }
}

fn status_style(level: StatusLevel) -> Style {
    match level {
        StatusLevel::Info => tone_style(Tone::Accent),
        StatusLevel::Error => tone_style(Tone::Error),
    }
}

fn hotkey(key: &str, label: &str) -> Span<'static> {
    Span::styled(
        format!("[{key}] {label}"),
        Style::default()
            .fg(Color::Rgb(144, 196, 125))
            .add_modifier(Modifier::BOLD),
    )
}

fn footer_hotkeys(width: u16) -> Line<'static> {
    if width < 92 {
        return Line::from(vec![
            hotkey("1-8", ""),
            Span::raw(" "),
            hotkey("j/k", ""),
            Span::raw(" "),
            hotkey("h/l", ""),
            Span::raw(" "),
            hotkey("↵", ""),
            Span::raw(" "),
            hotkey("space", ""),
            Span::raw(" "),
            hotkey("i/u/x", ""),
            Span::raw(" "),
            hotkey("r", ""),
            Span::raw(" "),
            hotkey("?", ""),
            Span::raw(" "),
            hotkey("q", ""),
        ]);
    }

    Line::from(vec![
        hotkey("1-8", "tab"),
        Span::raw("  "),
        hotkey("j/k", "move"),
        Span::raw("  "),
        hotkey("h/l", "pane"),
        Span::raw("  "),
        hotkey("enter", "child"),
        Span::raw("  "),
        hotkey("space", "apply"),
        Span::raw("  "),
        hotkey("i/u/x", "profile/danger"),
        Span::raw("  "),
        hotkey("r", "sync"),
        Span::raw("  "),
        hotkey("?", "help"),
        Span::raw("  "),
        hotkey("q", "quit"),
    ])
}

fn pane_widths(area: Rect, view: &TabView) -> (u16, u16) {
    let mut left = desired_list_width(&view.left_title, &view.left_items).max(24);
    let mut center = desired_list_width(&view.center_title, &view.center_items).max(28);
    let min_right = 28u16;

    let available = area.width.saturating_sub(min_right);
    if left + center > available {
        let overflow = left + center - available;
        let left_reduction = overflow / 2;
        let center_reduction = overflow - left_reduction;
        left = left.saturating_sub(left_reduction).max(22);
        center = center.saturating_sub(center_reduction).max(24);
    }

    (left, center)
}

fn desired_list_width(title: &str, items: &[ItemLine]) -> u16 {
    let title_width = UnicodeWidthStr::width(title) as u16 + 4;
    let item_width = items
        .iter()
        .map(|item| {
            let label = UnicodeWidthStr::width(item.label.as_str()) as u16;
            let meta = UnicodeWidthStr::width(item.meta.as_str()) as u16;
            if item.meta.is_empty() {
                label + 5
            } else {
                label + meta + 7
            }
        })
        .max()
        .unwrap_or(12);
    title_width.max(item_width).min(42)
}

const fn tab_title(tab: Tab, compact: bool) -> &'static str {
    if !compact {
        return tab.title();
    }

    match tab {
        Tab::Home => "Home",
        Tab::Proxies => "Proxy",
        Tab::Profiles => "Profiles",
        Tab::Connections => "Conn",
        Tab::Rules => "Rules",
        Tab::Logs => "Logs",
        Tab::Unlock => "Unlock",
        Tab::Settings => "Set",
    }
}

fn truncate(value: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(value) <= width {
        return value.to_string();
    }
    if width <= 1 {
        return "…".to_string();
    }

    let mut output = String::new();
    let mut current_width = 0usize;
    for character in value.chars() {
        let char_width = UnicodeWidthStr::width(character.encode_utf8(&mut [0; 4]));
        if current_width + char_width >= width {
            break;
        }
        output.push(character);
        current_width += char_width;
    }
    output.push('…');
    output
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}
