use crate::frecency::FrecencyStore;
use crate::protocol::TabInfo;
use crate::search::{rank_tabs, RankedTab};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};
use ratatui::Terminal;
use std::collections::HashSet;
use std::io::{self, Stdout};

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<(Self, Terminal<CrosstermBackend<Stdout>>)> {
        let guard = Self;
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        Ok((guard, terminal))
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let mut stdout = io::stdout();
        let _ = execute!(stdout, LeaveAlternateScreen);
    }
}

/// Opens an interactive fuzzy picker over `tabs` and returns the chosen tab, if any.
pub fn pick_tab_interactive(
    tabs: &[TabInfo],
    initial_query: &str,
    frecency: &FrecencyStore,
) -> io::Result<Option<TabInfo>> {
    let (_guard, mut terminal) = TerminalGuard::enter()?;

    let mut query = initial_query.to_string();
    let mut ranked = rank_tabs(tabs, &query, frecency);
    let mut list_state = ListState::default();
    if !ranked.is_empty() {
        list_state.select(Some(0));
    }

    loop {
        terminal.draw(|frame| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(3),
                    Constraint::Length(1),
                ])
                .split(frame.area());

            let header_title = format!(" ztab ({}/{}) ", ranked.len(), tabs.len());
            let input = Paragraph::new(Line::from(vec![
                Span::styled("> ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
                Span::raw(&query),
            ]))
            .block(Block::default().borders(Borders::ALL).title(header_title));
            frame.render_widget(input, chunks[0]);

            // Position cursor at end of query inside the input box.
            let cursor_x = chunks[0].x + 3 + query.chars().count() as u16;
            let cursor_y = chunks[0].y + 1;
            if cursor_x < chunks[0].x + chunks[0].width.saturating_sub(1) {
                frame.set_cursor_position((cursor_x, cursor_y));
            }

            let items: Vec<ListItem> = ranked
                .iter()
                .map(|entry| render_item(entry))
                .collect();

            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title(" Open Tabs "))
                .highlight_style(
                    Style::default()
                        .bg(Color::DarkGray)
                        .add_modifier(Modifier::BOLD),
                )
                .highlight_symbol("▶ ");

            frame.render_stateful_widget(list, chunks[1], &mut list_state);

            let help = Paragraph::new(" ↑/↓ or Ctrl+J/K: move   Enter: open tab   Ctrl+U: clear   Esc: cancel")
                .style(Style::default().fg(Color::DarkGray));
            frame.render_widget(help, chunks[2]);
        })?;

        if let Event::Key(key) = event::read()? {
            if key.kind != KeyEventKind::Press {
                continue;
            }

            match (key.code, key.modifiers) {
                (KeyCode::Esc, _) | (KeyCode::Char('c'), KeyModifiers::CONTROL) => {
                    return Ok(None);
                }
                (KeyCode::Enter, _) => {
                    let chosen = list_state
                        .selected()
                        .and_then(|idx| ranked.get(idx))
                        .map(|r| r.tab.clone());
                    return Ok(chosen);
                }
                (KeyCode::Up, _)
                | (KeyCode::Char('p'), KeyModifiers::CONTROL)
                | (KeyCode::Char('k'), KeyModifiers::CONTROL) => {
                    move_selection(&mut list_state, ranked.len(), -1);
                }
                (KeyCode::Down, _)
                | (KeyCode::Char('n'), KeyModifiers::CONTROL)
                | (KeyCode::Char('j'), KeyModifiers::CONTROL) => {
                    move_selection(&mut list_state, ranked.len(), 1);
                }
                (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                    query.clear();
                    update_ranked(&mut ranked, tabs, &query, frecency, &mut list_state);
                }
                (KeyCode::Backspace, _) => {
                    query.pop();
                    update_ranked(&mut ranked, tabs, &query, frecency, &mut list_state);
                }
                (KeyCode::Char(c), m) if !m.contains(KeyModifiers::CONTROL) && !m.contains(KeyModifiers::ALT) => {
                    query.push(c);
                    update_ranked(&mut ranked, tabs, &query, frecency, &mut list_state);
                }
                _ => {}
            }
        }
    }
}

fn update_ranked(
    ranked: &mut Vec<RankedTab>,
    tabs: &[TabInfo],
    query: &str,
    frecency: &FrecencyStore,
    list_state: &mut ListState,
) {
    *ranked = rank_tabs(tabs, query, frecency);
    if ranked.is_empty() {
        list_state.select(None);
    } else {
        list_state.select(Some(0));
    }
}

fn move_selection(list_state: &mut ListState, len: usize, delta: isize) {
    if len == 0 {
        list_state.select(None);
        return;
    }
    let current = list_state.selected().unwrap_or(0) as isize;
    let next = (current + delta).rem_euclid(len as isize) as usize;
    list_state.select(Some(next));
}

fn render_item(entry: &RankedTab) -> ListItem<'static> {
    let mut spans = Vec::new();

    if entry.tab.pinned {
        spans.push(Span::styled("[pin] ", Style::default().fg(Color::Magenta)));
    }
    if entry.tab.audible {
        spans.push(Span::styled("[♪] ", Style::default().fg(Color::Green)));
    }
    if let Some(ref group) = entry.tab.group_title {
        if !group.is_empty() {
            spans.push(Span::styled(
                format!("[{group}] "),
                Style::default().fg(Color::Blue),
            ));
        }
    }

    let title_text = if entry.tab.title.is_empty() {
        "(untitled)"
    } else {
        &entry.tab.title
    };
    spans.extend(highlight_spans(
        title_text,
        &entry.title_indices,
        Style::default().fg(Color::White),
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    ));

    spans.push(Span::styled("  ", Style::default()));
    spans.extend(highlight_spans(
        &entry.display_url,
        &entry.url_indices,
        Style::default().fg(Color::DarkGray),
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    ));

    ListItem::new(Line::from(spans))
}

fn highlight_spans(
    text: &str,
    indices: &[u32],
    normal_style: Style,
    match_style: Style,
) -> Vec<Span<'static>> {
    if indices.is_empty() {
        return vec![Span::styled(text.to_string(), normal_style)];
    }

    let idx_set: HashSet<usize> = indices.iter().map(|&i| i as usize).collect();
    let mut spans = Vec::new();
    let mut buf = String::new();
    let mut buf_is_match = false;

    for (char_idx, ch) in text.chars().enumerate() {
        let is_match = idx_set.contains(&char_idx);
        if buf.is_empty() {
            buf_is_match = is_match;
            buf.push(ch);
        } else if is_match == buf_is_match {
            buf.push(ch);
        } else {
            spans.push(Span::styled(
                std::mem::take(&mut buf),
                if buf_is_match { match_style } else { normal_style },
            ));
            buf_is_match = is_match;
            buf.push(ch);
        }
    }

    if !buf.is_empty() {
        spans.push(Span::styled(
            buf,
            if buf_is_match { match_style } else { normal_style },
        ));
    }

    spans
}
