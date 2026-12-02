// @amadeus-header
// summary: TUI component implementation for input.
// layer: ui
// status: active
// feature_flags:
// - tui
// provides:
// - module: crate::ui::components::input
// - type: crate::ui::components::input::InputComponent
// uses:
// - type: crate::commands::ActiveCitationQuery
// - type: crate::commands::CitationCandidate
// - module: crate::ui::components::completion
// - module: crate::ui::get_colors
// - module: crate::ui::i18n
// - runtime: ratatui terminal rendering
// invariants:
// - The visible composer can render cite chips while the underlying buffer stores markdown links.
// side_effects: none
// tests:
// - tests/tui_snapshot_test.rs
// @end-amadeus-header

use std::path::{Path, PathBuf};

#[cfg(test)]
use amadeus_core::parse_render_spans;
use amadeus_core::{
    apply_citation_candidate, filter_citation_candidates, find_active_citation_query,
    format_citation_markdown, normalize_pasted_path, scan_workspace_citation_candidates,
    ActiveCitationQuery, CitationCandidate,
};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};
use tui_textarea::{CursorMove, TextArea};
use unicode_width::UnicodeWidthStr;

use crate::ui::components::completion::{render_completion_lines, CompletionState};
use crate::ui::get_colors;
#[cfg(test)]
use crate::ui::semantic_colors::SemanticColors;

/// Example text inside the `Try "…"` hint (configurable, English UI).
const TRY_PROMPT_ENV: &str = "AMADEUS_TRY_PROMPT";
const DEFAULT_TRY_PROMPT: &str = "how does src/main.rs work?";

const SHORTCUTS: &[(&str, &str)] = &[
    ("Enter", "sidebar.send"),
    ("Ctrl+C", "input.cancel_exit"),
    ("Alt+B", "input.word_back"),
    ("Ctrl+Enter", "sidebar.new_line"),
    ("Esc", "input.normal_mode"),
    ("Alt+S", "input.skills"),
    ("Up/Down", "sidebar.history"),
    ("Ctrl+O", "sidebar.expand_tools"),
    ("Ctrl+]", "input.to_child"),
    ("Tab", "input.next_session"),
    ("Ctrl+K", "input.clear_to_end"),
    ("Ctrl+[", "input.to_parent"),
    ("Shift+Tab", "input.prev_session"),
    ("Ctrl+Bksp", "input.close_session"),
    ("Shift+Up/Dn", "input.scroll"),
];

fn try_prompt_from_env() -> String {
    match std::env::var(TRY_PROMPT_ENV) {
        Ok(s) => {
            let t = s.trim().to_string();
            if t.is_empty() {
                DEFAULT_TRY_PROMPT.to_string()
            } else {
                t
            }
        }
        Err(_) => DEFAULT_TRY_PROMPT.to_string(),
    }
}

/// Claude Code–style placeholder: same line as `❯`, sample replaces when user types.
fn composer_placeholder() -> String {
    if std::env::var(TRY_PROMPT_ENV).is_ok() {
        format!("Try \"{}\"", try_prompt_from_env())
    } else {
        crate::ui::i18n::text("input.placeholder").to_string()
    }
}

fn truncate_with_ellipsis(s: &str, max_len: usize) -> String {
    if s.chars().count() <= max_len {
        s.to_string()
    } else {
        let end = s
            .char_indices()
            .nth(max_len.saturating_sub(1))
            .map(|(i, _)| i)
            .unwrap_or(s.len());
        format!("{}…", &s[..end])
    }
}

pub struct InputComponent {
    workdir: PathBuf,
    textarea: TextArea<'static>,
    history: Vec<String>,
    history_index: Option<usize>,
    current_draft: String,
    status_hint: Option<String>,
    completion: CompletionState,
    citation_candidates: Vec<CitationCandidate>,
    citation_matches: Vec<CitationCandidate>,
    active_citation_query: Option<ActiveCitationQuery>,
    citation_selected_index: usize,
    btw_dropup: Option<BtwDropupState>,
    shortcuts_visible: bool,
    shortcut_scroll: u16,
    placeholder_visible: bool,
    shell_mode: bool,
}

struct BtwDropupState {
    command: String,
    lines: Vec<String>,
    is_error: bool,
}

impl InputComponent {
    pub fn new() -> Self {
        let workdir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self::new_with_workdir(workdir)
    }

    pub fn new_with_workdir(workdir: PathBuf) -> Self {
        let mut textarea = TextArea::default();
        let colors = get_colors();
        let citation_candidates = scan_workspace_citation_candidates(&workdir).unwrap_or_default();

        textarea.set_block(Self::textarea_block());
        textarea.set_style(Style::default().fg(colors.text.primary));
        textarea.set_cursor_style(
            Style::default()
                .fg(colors.text.link)
                .add_modifier(Modifier::REVERSED),
        );
        textarea.set_placeholder_style(
            Style::default()
                .fg(colors.ui.comment)
                .add_modifier(Modifier::ITALIC),
        );
        textarea.set_placeholder_text(composer_placeholder());

        let mut input = Self {
            workdir,
            textarea,
            history: Vec::new(),
            history_index: None,
            current_draft: String::new(),
            status_hint: None,
            completion: CompletionState::new(),
            citation_candidates,
            citation_matches: Vec::new(),
            active_citation_query: None,
            citation_selected_index: 0,
            btw_dropup: None,
            shortcuts_visible: false,
            shortcut_scroll: 0,
            placeholder_visible: true,
            shell_mode: false,
        };
        input.refresh_suggestions();
        input
    }

    pub fn get_input(&self) -> String {
        self.textarea.lines().join("\n")
    }

    pub fn clear(&mut self) {
        let input = self.get_input();
        if !input.trim().is_empty() {
            self.history.push(input);
        }
        self.textarea = TextArea::default();
        self.setup_textarea();
        self.history_index = None;
        self.current_draft.clear();
        self.clear_btw_dropup();
        self.shell_mode = false;
        self.refresh_suggestions();
    }

    pub fn is_shell_mode(&self) -> bool {
        self.shell_mode
    }

    pub fn shell_command(&self) -> Option<String> {
        if self.shell_mode {
            let input = self.get_input();
            let cmd = input.trim();
            if !cmd.is_empty() {
                Some(cmd.to_string())
            } else {
                None
            }
        } else {
            None
        }
    }

    fn textarea_block() -> Block<'static> {
        Block::default().borders(Borders::NONE)
    }

    fn setup_textarea(&mut self) {
        let colors = get_colors();

        self.textarea.set_block(Self::textarea_block());
        self.textarea
            .set_style(Style::default().fg(colors.text.primary));
        self.textarea.set_cursor_style(
            Style::default()
                .fg(colors.text.link)
                .add_modifier(Modifier::REVERSED),
        );
        self.textarea.set_placeholder_style(
            Style::default()
                .fg(colors.ui.comment)
                .add_modifier(Modifier::ITALIC),
        );
        let placeholder = if self.placeholder_visible {
            composer_placeholder()
        } else {
            String::new()
        };
        self.textarea.set_placeholder_text(placeholder);
    }

    pub fn set_placeholder_visible(&mut self, visible: bool) {
        self.placeholder_visible = visible;
        self.setup_textarea();
    }

    pub fn history_up(&mut self) {
        if self.history.is_empty() {
            return;
        }

        if self.history_index.is_none() {
            self.current_draft = self.get_input();
            self.history_index = Some(self.history.len() - 1);
        } else if let Some(idx) = self.history_index {
            if idx > 0 {
                self.history_index = Some(idx - 1);
            }
        }

        if let Some(idx) = self.history_index {
            self.set_text(&self.history[idx].clone());
        }
    }

    pub fn history_down(&mut self) {
        if let Some(idx) = self.history_index {
            if idx + 1 >= self.history.len() {
                self.history_index = None;
                self.set_text(&self.current_draft.clone());
            } else {
                self.history_index = Some(idx + 1);
                self.set_text(&self.history[idx + 1].clone());
            }
        }
    }

    fn set_text(&mut self, text: &str) {
        self.set_text_and_cursor(text, None);
    }

    fn set_text_and_cursor(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        let lines: Vec<String> = text.lines().map(String::from).collect();
        self.textarea = TextArea::new(lines);
        self.setup_textarea();
        if let Some((row, col)) = cursor {
            self.textarea
                .move_cursor(CursorMove::Jump(row as u16, col as u16));
        } else {
            self.textarea.move_cursor(CursorMove::End);
        }
        self.refresh_suggestions();
    }

    pub fn insert_newline(&mut self) {
        self.clear_btw_dropup();
        self.textarea.insert_newline();
        self.refresh_suggestions();
    }

    pub fn handle_char(&mut self, c: char) {
        self.clear_btw_dropup();
        let was_empty = self.get_input().is_empty();
        if was_empty && c == '!' {
            self.shell_mode = true;
            self.refresh_suggestions();
            return;
        }
        self.textarea.insert_char(c);
        self.refresh_suggestions();
    }

    pub fn handle_backspace(&mut self) {
        self.clear_btw_dropup();
        if self.shell_mode && self.get_input().is_empty() {
            self.shell_mode = false;
            self.refresh_suggestions();
            return;
        }
        self.textarea.delete_char();
        self.refresh_suggestions();
    }

    pub fn handle_delete(&mut self) {
        self.clear_btw_dropup();
        self.textarea.delete_next_char();
        self.refresh_suggestions();
    }

    pub fn move_cursor_left(&mut self) {
        self.clear_btw_dropup();
        self.textarea.move_cursor(CursorMove::Back);
        self.refresh_suggestions();
    }

    pub fn move_cursor_right(&mut self) {
        self.clear_btw_dropup();
        self.textarea.move_cursor(CursorMove::Forward);
        self.refresh_suggestions();
    }

    pub fn move_cursor_line_start(&mut self) {
        self.clear_btw_dropup();
        self.textarea.move_cursor(CursorMove::Head);
        self.refresh_suggestions();
    }

    pub fn move_cursor_line_end(&mut self) {
        self.clear_btw_dropup();
        self.textarea.move_cursor(CursorMove::End);
        self.refresh_suggestions();
    }

    pub fn move_cursor_word_forward(&mut self) {
        self.clear_btw_dropup();
        self.textarea.move_cursor(CursorMove::WordForward);
        self.refresh_suggestions();
    }

    pub fn move_cursor_word_back(&mut self) {
        self.clear_btw_dropup();
        self.textarea.move_cursor(CursorMove::WordBack);
        self.refresh_suggestions();
    }

    pub fn move_cursor_up(&mut self) {
        self.textarea.move_cursor(CursorMove::Up);
        self.refresh_suggestions();
    }

    pub fn move_cursor_down(&mut self) {
        self.textarea.move_cursor(CursorMove::Down);
        self.refresh_suggestions();
    }

    pub fn delete_line_by_end(&mut self) {
        self.clear_btw_dropup();
        self.textarea.delete_line_by_end();
        self.refresh_suggestions();
    }

    pub fn delete_line_by_head(&mut self) {
        self.clear_btw_dropup();
        self.textarea.delete_line_by_head();
        self.refresh_suggestions();
    }

    pub fn delete_word(&mut self) {
        self.clear_btw_dropup();
        self.textarea.delete_word();
        self.refresh_suggestions();
    }

    pub fn delete_next_word(&mut self) {
        self.clear_btw_dropup();
        self.textarea.delete_next_word();
        self.refresh_suggestions();
    }

    pub fn handle_paste(&mut self, pasted: &str) {
        self.clear_btw_dropup();
        let normalized = if !pasted.contains('\n') && !pasted.contains('\r') {
            normalize_pasted_path(pasted)
        } else {
            None
        };

        if let Some(path) = normalized {
            if path.exists()
                && (path.is_file() || path.is_dir())
                && self.path_is_visible_to_citation(&path)
            {
                if let Some(markdown) = format_citation_markdown(&path) {
                    self.textarea.insert_str(markdown);
                    self.refresh_suggestions();
                    return;
                }
            }
        }

        self.textarea.insert_str(pasted);
        self.refresh_suggestions();
    }

    fn shortcut_columns(width: u16) -> usize {
        usize::from(width / 25).clamp(1, 3)
    }

    fn shortcuts_lines(width: u16) -> Vec<Line<'static>> {
        let colors = get_colors();
        let key_style = Style::default().fg(colors.text.accent);
        let desc_style = Style::default().fg(colors.text.secondary);
        let columns = Self::shortcut_columns(width);
        let cell_width = usize::from(width) / columns;

        SHORTCUTS
            .chunks(columns)
            .map(|row| {
                let mut spans = Vec::new();
                for (index, (key, message)) in row.iter().enumerate() {
                    let label = crate::ui::i18n::text(message).trim();
                    let prefix = format!(" {key:<10} ");
                    let padding = cell_width.saturating_sub(prefix.width() + label.width());
                    spans.push(Span::styled(prefix, key_style));
                    spans.push(Span::styled(label, desc_style));
                    if index + 1 < row.len() {
                        spans.push(Span::raw(" ".repeat(padding)));
                    }
                }
                Line::from(spans)
            })
            .collect()
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        let colors = get_colors();
        let rule_style = Style::default().fg(colors.ui.dark);
        let hint_height = u16::from(self.status_hint.is_some());
        self.completion.sync_language();
        self.setup_textarea();
        self.refresh_suggestions();

        let comp_rows = if self.citation_completion_is_visible() {
            self.citation_visible_count() as u16
        } else if let Some(dropup) = self.btw_dropup.as_ref() {
            1u16.saturating_add(dropup.lines.len() as u16)
        } else if self.completion.is_visible() {
            self.completion.visible_count() as u16
        } else {
            0
        };

        let non_inner = 3u16.saturating_add(hint_height).saturating_add(comp_rows);
        if area.height <= non_inner {
            return;
        }
        let inner_h = area.height.saturating_sub(non_inner).max(1);

        let mut constraints: Vec<Constraint> = vec![Constraint::Length(1)];
        if self.status_hint.is_some() {
            constraints.push(Constraint::Length(1));
        }
        if comp_rows > 0 {
            constraints.push(Constraint::Length(comp_rows));
        }
        constraints.push(Constraint::Length(inner_h));
        constraints.push(Constraint::Length(1));
        constraints.push(Constraint::Length(1));

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);

        let mut idx = 0;
        let top_rule_idx = idx;
        idx += 1;
        let hint_idx = if self.status_hint.is_some() {
            let h = idx;
            idx += 1;
            Some(h)
        } else {
            None
        };
        let comp_idx = if comp_rows > 0 {
            let c = idx;
            idx += 1;
            Some(c)
        } else {
            None
        };
        let inner_idx = idx;
        idx += 1;
        let bottom_rule_idx = idx;
        idx += 1;
        let shortcuts_idx = idx;

        let w = area.width.max(1) as usize;
        let rule: String = "─".repeat(w);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(rule.clone(), rule_style))),
            chunks[top_rule_idx],
        );

        if self.shortcuts_visible {
            let shortcut_lines = Self::shortcuts_lines(area.width);
            let visible = chunks[inner_idx];
            let max_scroll = (shortcut_lines.len() as u16).saturating_sub(visible.height);
            self.shortcut_scroll = self.shortcut_scroll.min(max_scroll);
            frame.render_widget(
                Paragraph::new(shortcut_lines).scroll((self.shortcut_scroll, 0)),
                visible,
            );
            if max_scroll > 0 {
                frame.render_widget(
                    Paragraph::new(crate::ui::i18n::text("input.scroll_shortcuts"))
                        .style(Style::default().fg(colors.text.secondary)),
                    chunks[shortcuts_idx],
                );
            }
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(rule, rule_style))),
                chunks[bottom_rule_idx],
            );
            return;
        }

        if let Some(hi) = hint_idx {
            if let Some(hint) = &self.status_hint {
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        format!("  {hint}"),
                        Style::default().fg(colors.text.secondary),
                    ))),
                    chunks[hi],
                );
            }
        }

        if let Some(ci) = comp_idx {
            if self.btw_dropup_is_visible() {
                self.render_btw_dropup(frame, chunks[ci]);
            } else if self.citation_completion_is_visible() {
                self.render_citation_lines(frame, chunks[ci]);
            } else {
                render_completion_lines(frame, chunks[ci], &self.completion);
            }
        }

        let inner = chunks[inner_idx];
        self.textarea.set_block(Self::textarea_block());
        let placeholder = if self.shell_mode {
            String::new()
        } else if self.placeholder_visible {
            composer_placeholder()
        } else {
            String::new()
        };
        self.textarea.set_placeholder_text(placeholder);

        const PROMPT: &str = "❯ ";
        const SHELL_PROMPT: &str = "$ ";
        let active_prompt = if self.shell_mode {
            SHELL_PROMPT
        } else {
            PROMPT
        };
        let gutter_w = (active_prompt.width() as u16).clamp(1, inner.width);
        let ta_w = inner.width.saturating_sub(gutter_w);
        if ta_w == 0 || inner.height == 0 {
            return;
        }
        let ta_rect = Rect {
            x: inner.x.saturating_add(gutter_w),
            y: inner.y,
            width: ta_w,
            height: inner.height,
        };
        let prompt_rect = Rect {
            x: inner.x,
            y: inner.y,
            width: gutter_w,
            height: 1.min(inner.height),
        };

        frame.render_widget(&self.textarea, ta_rect);

        let prompt_color = if self.shell_mode {
            colors.status.warning
        } else {
            colors.text.accent
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                active_prompt,
                Style::default().fg(prompt_color),
            )))
            .alignment(Alignment::Left),
            prompt_rect,
        );

        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(rule, rule_style))),
            chunks[bottom_rule_idx],
        );

        if comp_rows == 0 {
            let hint_text = if self.shell_mode {
                crate::ui::i18n::text("input.shell_hint")
            } else {
                crate::ui::i18n::text("input.shortcuts_hint")
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    hint_text,
                    Style::default().fg(colors.ui.comment),
                ))),
                chunks[shortcuts_idx],
            );
        }
    }

    /// Get the currently selected completion command, if any.
    pub fn get_completion(&self) -> Option<String> {
        if self.citation_completion_is_visible() {
            self.citation_matches
                .get(self.citation_selected_index)
                .map(|candidate| candidate.label.clone())
        } else {
            self.completion.selected().map(|c| c.name.clone())
        }
    }

    /// Check if completion popup is visible.
    pub fn completion_is_visible(&self) -> bool {
        self.btw_dropup_is_visible()
            || self.citation_completion_is_visible()
            || self.completion.is_visible()
    }

    /// Move selection up in completion list.
    pub fn completion_select_up(&mut self) {
        if self.btw_dropup_is_visible() {
            return;
        }
        if self.citation_completion_is_visible() {
            self.citation_selected_index = self.citation_selected_index.saturating_sub(1);
        } else {
            self.completion.select_up();
        }
    }

    /// Move selection down in completion list.
    pub fn completion_select_down(&mut self) {
        if self.btw_dropup_is_visible() {
            return;
        }
        if self.citation_completion_is_visible() {
            if !self.citation_matches.is_empty() {
                self.citation_selected_index =
                    (self.citation_selected_index + 1) % self.citation_matches.len();
            }
        } else {
            self.completion.select_down();
        }
    }

    pub fn force_show_completion(&mut self) {
        let input = self.get_input();
        self.clear_btw_dropup();
        self.completion.update(&input);
        self.refresh_suggestions();
    }

    /// Apply the selected completion (replace input with command).
    pub fn apply_completion(&mut self) {
        if self.btw_dropup_is_visible() {
            return;
        }
        if self.citation_completion_is_visible() {
            if let (Some(query), Some(candidate)) = (
                self.active_citation_query.clone(),
                self.citation_matches
                    .get(self.citation_selected_index)
                    .cloned(),
            ) {
                let applied = apply_citation_candidate(&self.get_input(), &query, &candidate);
                self.set_text_and_cursor(&applied.text, Some(applied.cursor));
            }
        } else if let Some(cmd) = self.completion.selected() {
            let lines: Vec<String> = vec![cmd.name.clone()];
            self.textarea = TextArea::new(lines);
            self.setup_textarea();
            self.refresh_suggestions();
        }
    }

    /// Returns the input height for a conventional 80-column terminal.
    pub fn height(&self) -> u16 {
        self.height_for_width(80)
    }

    /// Returns the height needed for the editor or its shortcut overlay.
    pub(crate) fn height_for_width(&self, width: u16) -> u16 {
        if self.shortcuts_visible {
            let rows = SHORTCUTS.len().div_ceil(Self::shortcut_columns(width));
            return rows as u16 + 3 + u16::from(self.status_hint.is_some());
        }

        let lines = self.textarea.lines();
        const INNER_COLS: usize = 76;
        fn line_visual_rows(line: &str, cols: usize) -> u16 {
            let w = line.width();
            if w == 0 {
                return 1;
            }
            ((w.saturating_add(cols).saturating_sub(1)) / cols).max(1) as u16
        }

        let mut editor_h: u16 = 0;
        for line in lines.iter() {
            editor_h = editor_h.saturating_add(line_visual_rows(line, INNER_COLS));
        }
        if editor_h == 0 {
            editor_h = 1;
        }

        let chrome = 3u16.saturating_add(u16::from(self.status_hint.is_some()));
        let total = chrome.saturating_add(editor_h);
        total.max(chrome.saturating_add(1)).min(15)
    }

    pub fn completion_height(&self) -> u16 {
        if let Some(dropup) = self.btw_dropup.as_ref() {
            1u16.saturating_add(dropup.lines.len() as u16)
        } else if self.citation_completion_is_visible() {
            self.citation_visible_count() as u16
        } else if self.completion.is_visible() {
            self.completion.visible_count() as u16
        } else {
            0
        }
    }

    /// Get input statistics: (character count, line count)
    pub fn get_stats(&self) -> (usize, usize) {
        let lines = self.textarea.lines();
        let line_count = lines.len();
        let char_count: usize = lines.iter().map(|l| l.chars().count()).sum();
        (char_count, line_count)
    }

    pub fn set_status_hint(&mut self, hint: Option<String>) {
        self.status_hint = hint;
    }

    pub fn show_shortcuts(&mut self, visible: bool) {
        self.shortcuts_visible = visible;
        self.shortcut_scroll = 0;
    }

    /// Moves the shortcut list by the requested number of rows.
    pub(crate) fn scroll_shortcuts(&mut self, rows: i16) {
        self.shortcut_scroll = self.shortcut_scroll.saturating_add_signed(rows);
    }

    pub fn is_shortcuts_visible(&self) -> bool {
        self.shortcuts_visible
    }

    pub fn set_btw_dropup(
        &mut self,
        command: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) {
        let lines = content
            .into()
            .lines()
            .take(4)
            .map(str::to_string)
            .collect::<Vec<_>>();
        self.btw_dropup = Some(BtwDropupState {
            command: command.into(),
            lines: if lines.is_empty() {
                vec![String::new()]
            } else {
                lines
            },
            is_error,
        });
    }

    pub fn clear_btw_dropup(&mut self) {
        self.btw_dropup = None;
    }

    pub fn btw_dropup_is_visible(&self) -> bool {
        self.btw_dropup.is_some()
    }

    fn citation_completion_is_visible(&self) -> bool {
        self.active_citation_query.is_some() && !self.citation_matches.is_empty()
    }

    fn citation_visible_count(&self) -> usize {
        6.min(self.citation_matches.len())
    }

    fn refresh_suggestions(&mut self) {
        let input = self.get_input();
        self.completion.update(&input);

        let cursor = self.textarea.cursor();
        self.active_citation_query = find_active_citation_query(&input, cursor);
        if let Some(query) = &self.active_citation_query {
            self.citation_matches =
                filter_citation_candidates(&self.citation_candidates, &query.query, 6);
            if self.citation_selected_index >= self.citation_matches.len() {
                self.citation_selected_index = 0;
            }
        } else {
            self.citation_matches.clear();
            self.citation_selected_index = 0;
        }
    }

    fn render_citation_lines(&self, frame: &mut Frame, area: Rect) {
        if !self.citation_completion_is_visible() || area.height == 0 {
            return;
        }

        let colors = get_colors();
        let width = area.width as usize;
        let desc_width = width.saturating_sub(24).saturating_sub(4);
        let lines: Vec<Line<'static>> = self
            .citation_matches
            .iter()
            .take(self.citation_visible_count())
            .enumerate()
            .map(|(idx, candidate)| {
                let token = format!("@{:<22}", candidate.label);
                let desc = if desc_width > 0 {
                    truncate_with_ellipsis(&candidate.relative_path, desc_width)
                } else {
                    String::new()
                };
                let is_selected = idx == self.citation_selected_index;
                let style = if is_selected {
                    Style::default()
                        .fg(colors.text.primary)
                        .bg(colors.background.message)
                } else {
                    Style::default().fg(colors.text.secondary)
                };

                Line::from(Span::styled(format!("  {token}{desc}"), style))
            })
            .collect();

        frame.render_widget(Paragraph::new(lines), area);
    }

    fn render_btw_dropup(&self, frame: &mut Frame, area: Rect) {
        let Some(dropup) = self.btw_dropup.as_ref() else {
            return;
        };
        if area.height == 0 {
            return;
        }

        let colors = get_colors();
        let command_style = Style::default()
            .fg(colors.text.primary)
            .bg(colors.background.message);
        let body_style = if dropup.is_error {
            Style::default().fg(colors.status.error)
        } else {
            Style::default().fg(colors.text.secondary)
        };

        let command_width = area.width.saturating_sub(2) as usize;
        let body_width = area.width.saturating_sub(6) as usize;
        let mut lines = Vec::with_capacity(dropup.lines.len().saturating_add(1));
        lines.push(Line::from(Span::styled(
            format!(
                "  {}",
                truncate_with_ellipsis(&dropup.command, command_width.max(1))
            ),
            command_style,
        )));
        lines.extend(dropup.lines.iter().map(|line| {
            let text = truncate_with_ellipsis(line, body_width.max(1));
            Line::from(vec![
                Span::styled("  └ ", Style::default().fg(colors.text.secondary)),
                Span::styled(text, body_style),
            ])
        }));

        frame.render_widget(Paragraph::new(lines), area);
    }

    #[cfg(test)]
    fn visible_input_lines(&self) -> Vec<Line<'static>> {
        let colors = get_colors();
        let input = self.get_input();
        let spans = parse_render_spans(&input);
        let lines = self.textarea.lines();

        lines
            .iter()
            .enumerate()
            .map(|(line_index, line)| {
                let line_spans = spans
                    .iter()
                    .filter(|span| span.line_index == line_index)
                    .cloned()
                    .collect::<Vec<_>>();
                build_visible_line(line, &line_spans, colors)
            })
            .collect()
    }

    fn path_is_visible_to_citation(&self, path: &Path) -> bool {
        if path.is_absolute() {
            path.starts_with(&self.workdir) || path.exists()
        } else {
            self.workdir.join(path).exists()
        }
    }
}

impl Default for InputComponent {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
fn build_visible_line(
    line: &str,
    spans: &[amadeus_core::CitationRenderSpan],
    colors: SemanticColors,
) -> Line<'static> {
    let mut rendered = Vec::new();
    let mut cursor = 0usize;
    let chars = line.chars().collect::<Vec<_>>();

    for span in spans {
        if span.start_col > cursor {
            rendered.push(Span::styled(
                chars[cursor..span.start_col].iter().collect::<String>(),
                Style::default().fg(colors.text.primary),
            ));
        }

        let raw_width = chars[span.start_col..span.end_col]
            .iter()
            .collect::<String>()
            .width();
        let visible = format!("@{}", span.label);
        let visible_width = visible.width();
        let padding = raw_width.saturating_sub(visible_width);

        rendered.push(Span::styled(
            visible,
            Style::default()
                .fg(colors.text.link)
                .bg(colors.background.message),
        ));
        if padding > 0 {
            rendered.push(Span::styled(
                " ".repeat(padding),
                Style::default()
                    .fg(colors.background.primary)
                    .bg(colors.background.primary),
            ));
        }
        cursor = span.end_col;
    }

    if cursor < chars.len() {
        rendered.push(Span::styled(
            chars[cursor..].iter().collect::<String>(),
            Style::default().fg(colors.text.primary),
        ));
    }

    if rendered.is_empty() {
        Line::from(String::new())
    } else {
        Line::from(rendered)
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
