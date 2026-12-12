//! Terminal widget: input handling, selection and mouse reporting.

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{TermMode, viewport_to_point};
use egui::{
    CursorIcon, Event, EventFilter, Id, ImeEvent, MouseWheelUnit, PointerButton, Pos2, Rect, Sense,
    Stroke, Ui, Vec2,
};

use super::input::{self, BUTTON_LEFT, BUTTON_MIDDLE, BUTTON_RIGHT, MOTION, WHEEL_DOWN, WHEEL_UP};
use super::render;
use crate::session::Session;
use crate::ui::fonts::TermFont;
use crate::ui::theme;

const PADDING: f32 = 6.0;
const SCROLL_LINES: f32 = 3.0;

#[derive(Clone, Default)]
struct ViewState {
    scroll_acc: f32,
    preedit: String,
    held_button: Option<u8>,
    last_cell: Option<(usize, usize)>,
    /// URL under the Ctrl+press, opened if the release is still on it.
    pending_url: Option<String>,
}

pub struct Output {
    /// Requested font size change (Ctrl + wheel).
    pub zoom: f32,
    /// Shell line submitted with Enter, including the prompt.
    pub command_line: Option<String>,
    /// Enter stays in the terminal. The app handles the line.
    pub swallow_enter: bool,
    /// The line above the command, used when the prompt prints the directory there.
    pub line_above: Option<String>,
    /// http(s) URL to open. Ctrl+click on text in the grid.
    pub open_url: Option<String>,
}

struct Grid {
    origin: Pos2,
    cell: Vec2,
    cols: usize,
    rows: usize,
}

impl Grid {
    fn cell_at(&self, pos: Pos2) -> (usize, usize, Side) {
        let rel = pos - self.origin;
        let x = (rel.x / self.cell.x).max(0.0);
        let col = (x as usize).min(self.cols - 1);
        let row = ((rel.y / self.cell.y).max(0.0) as usize).min(self.rows - 1);
        let side = if x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (col, row, side)
    }

    fn point_at(&self, offset: usize, pos: Pos2) -> (Point, Side) {
        let (col, row, side) = self.cell_at(pos);
        (
            viewport_to_point(offset, Point::new(row, Column(col))),
            side,
        )
    }
}

pub fn show(ui: &mut Ui, session: &mut Session, font: &TermFont, want_focus: bool) -> Output {
    let rect = ui.available_rect_before_wrap();
    let id = Id::new(("terminal", session.id));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let inner = rect.shrink(PADDING);
    let grid = Grid {
        origin: inner.min,
        cell: font.cell,
        cols: ((inner.width() / font.cell.x) as usize).max(2),
        rows: ((inner.height() / font.cell.y) as usize).max(1),
    };
    session.resize(grid.cols, grid.rows, font.cell.x, font.cell.y);

    if want_focus || response.clicked() || response.drag_started() || response.secondary_clicked() {
        response.request_focus();
    }
    let focused = response.has_focus();
    if focused {
        let filter = EventFilter {
            tab: true,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
    }

    let mut state: ViewState = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let mut out = Output {
        zoom: 0.0,
        command_line: None,
        swallow_enter: false,
        line_above: None,
        open_url: None,
    };
    let (events, modifiers, press_origin) =
        ui.input(|i| (i.events.clone(), i.modifiers, i.pointer.press_origin()));
    let hovered = response.contains_pointer();

    let mut term = session.term.lock();
    let mode = *term.mode();
    let mouse_mode = mode.intersects(TermMode::MOUSE_MODE) && !modifiers.shift;
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let mut send: Vec<u8> = Vec::new();
    let mut typed = false;
    let mut extend_selection = false;

    for event in &events {
        match event {
            Event::Text(text) if focused && (!modifiers.alt || modifiers.ctrl) => {
                if has_selection(&term) {
                    extend_selection = true;
                } else {
                    send.extend_from_slice(text.as_bytes());
                    typed = true;
                }
            }
            Event::Ime(ImeEvent::Preedit { text, .. }) if focused => state.preedit = text.clone(),
            Event::Ime(ImeEvent::Commit(text)) if focused => {
                state.preedit.clear();
                if has_selection(&term) {
                    extend_selection = true;
                } else {
                    send.extend_from_slice(text.as_bytes());
                    typed = true;
                }
            }
            Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } if focused => {
                if has_selection(&term) && extends_selection(*key, *m) {
                    extend_selection = true;
                    continue;
                }
                if *key == egui::Key::Enter && m.is_none() && !mode.contains(TermMode::ALT_SCREEN) {
                    let line = submitted_line(&term);
                    if session.wants_cursor(&line) {
                        out.swallow_enter = true;
                        out.line_above = line_above(&term);
                    }
                    out.command_line = Some(line);
                }
                let page = match key {
                    egui::Key::PageUp => Some(Scroll::PageUp),
                    egui::Key::PageDown => Some(Scroll::PageDown),
                    _ => None,
                };
                let swallow = out.swallow_enter && *key == egui::Key::Enter;
                if let Some(scroll) =
                    page.filter(|_| m.shift && !m.ctrl && !mode.contains(TermMode::ALT_SCREEN))
                {
                    term.scroll_display(scroll);
                } else if !swallow
                    && let Some(bytes) =
                        input::encode_key(*key, *m, mode.contains(TermMode::APP_CURSOR))
                {
                    send.extend(bytes);
                    typed = true;
                }
            }
            Event::Copy if focused => match term.selection_to_string().filter(|s| !s.is_empty()) {
                Some(text) => {
                    ui.ctx().copy_text(text);
                    term.selection = None;
                }
                None => {
                    send.push(0x03);
                    typed = true;
                }
            },
            Event::Cut if focused => {
                send.extend_from_slice(if modifiers.ctrl {
                    b"\x18"
                } else {
                    b"\x1b[3;2~"
                });
                typed = true;
            }
            Event::Paste(text) if focused => {
                send.extend(input::encode_paste(
                    text,
                    mode.contains(TermMode::BRACKETED_PASTE),
                ));
                typed = true;
            }
            Event::MouseWheel {
                unit,
                delta,
                modifiers: m,
                ..
            } if hovered => {
                if m.ctrl {
                    out.zoom += delta.y.signum();
                    continue;
                }
                state.scroll_acc += match unit {
                    MouseWheelUnit::Line => delta.y * SCROLL_LINES,
                    MouseWheelUnit::Point => delta.y / font.cell.y,
                    MouseWheelUnit::Page => delta.y * grid.rows as f32,
                };
                let lines = state.scroll_acc.trunc() as i32;
                state.scroll_acc -= lines as f32;
                if lines == 0 {
                    continue;
                }
                let pos = ui.input(|i| i.pointer.hover_pos()).unwrap_or(inner.min);
                let (col, row, _) = grid.cell_at(pos);
                for _ in 0..lines.unsigned_abs() {
                    if mouse_mode {
                        let button = if lines > 0 { WHEEL_UP } else { WHEEL_DOWN };
                        send.extend(
                            input::encode_mouse(button, true, col, row, *m, sgr)
                                .unwrap_or_default(),
                        );
                    } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
                        let dir = if lines > 0 { 'A' } else { 'B' };
                        let prefix = if mode.contains(TermMode::APP_CURSOR) {
                            "\x1bO"
                        } else {
                            "\x1b["
                        };
                        send.extend(format!("{prefix}{dir}").bytes());
                    }
                }
                if !mouse_mode && !mode.contains(TermMode::ALT_SCREEN) {
                    term.scroll_display(Scroll::Delta(lines));
                }
            }
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                ..
            } if state.pending_url.is_some() => {
                let armed = state.pending_url.take();
                if rect.contains(*pos) && url_at(&term, &grid, *pos) == armed {
                    out.open_url = armed;
                }
            }
            Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: m,
            } if rect.contains(*pos) => {
                if *button == PointerButton::Primary
                    && *pressed
                    && m.ctrl
                    && !m.shift
                    && let Some(url) = url_at(&term, &grid, *pos)
                {
                    state.pending_url = Some(url);
                    continue;
                }
                if !mouse_mode {
                    continue;
                }
                let code = match button {
                    PointerButton::Primary => BUTTON_LEFT,
                    PointerButton::Middle => BUTTON_MIDDLE,
                    PointerButton::Secondary => BUTTON_RIGHT,
                    _ => continue,
                };
                let (col, row, _) = grid.cell_at(*pos);
                state.held_button = pressed.then_some(code);
                state.last_cell = Some((col, row));
                send.extend(
                    input::encode_mouse(code, *pressed, col, row, *m, sgr).unwrap_or_default(),
                );
            }
            Event::PointerMoved(pos) if mouse_mode && rect.contains(*pos) => {
                let (col, row, _) = grid.cell_at(*pos);
                if state.last_cell == Some((col, row)) {
                    continue;
                }
                state.last_cell = Some((col, row));
                let button = match state.held_button {
                    Some(b) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => b,
                    None if mode.contains(TermMode::MOUSE_MOTION) => input::BUTTON_RELEASE,
                    _ => continue,
                };
                send.extend(
                    input::encode_mouse(button + MOTION, true, col, row, modifiers, sgr)
                        .unwrap_or_default(),
                );
            }
            _ => {}
        }
    }

    let link_hover = hovered
        && modifiers.ctrl
        && !modifiers.shift
        && ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|pos| url_at(&term, &grid, pos).is_some());
    if link_hover {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    } else if hovered && !mouse_mode {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }

    if !mouse_mode {
        let follow_link = state.pending_url.is_some() || out.open_url.is_some();
        if !follow_link && let Some(pos) = response.interact_pointer_pos() {
            if response.triple_clicked() {
                let (point, side) = grid.point_at(term.grid().display_offset(), pos);
                term.selection = Some(Selection::new(SelectionType::Lines, point, side));
            } else if response.double_clicked() {
                let (point, side) = grid.point_at(term.grid().display_offset(), pos);
                term.selection = Some(Selection::new(SelectionType::Semantic, point, side));
            } else if response.drag_started_by(PointerButton::Primary) {
                let offset = term.grid().display_offset();
                let (start, start_side) = grid.point_at(offset, press_origin.unwrap_or(pos));
                let (point, side) = grid.point_at(offset, pos);
                let mut selection = Selection::new(SelectionType::Simple, start, start_side);
                selection.update(point, side);
                term.selection = Some(selection);
            } else if response.dragged_by(PointerButton::Primary) {
                if term.selection.is_some() {
                    let delta = selection_scroll(pos, &grid);
                    if delta != 0 {
                        let before = term.grid().display_offset();
                        term.scroll_display(Scroll::Delta(delta));
                        if term.grid().display_offset() != before {
                            ui.ctx().request_repaint();
                        }
                    }
                }
                let (point, side) = grid.point_at(term.grid().display_offset(), pos);
                if let Some(selection) = term.selection.as_mut() {
                    selection.update(point, side);
                }
            } else if response.clicked() {
                term.selection = None;
            }
        }
        if response.secondary_clicked() {
            match term.selection_to_string().filter(|s| !s.is_empty()) {
                Some(text) => {
                    ui.ctx().copy_text(text);
                    term.selection = None;
                }
                None => {
                    if let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                        send.extend(input::encode_paste(
                            &text,
                            mode.contains(TermMode::BRACKETED_PASTE),
                        ));
                        typed = true;
                    }
                }
            }
        }
    }

    if extend_selection && !typed {
        extend_selection_to_bottom(&mut term);
    } else if typed {
        term.selection = None;
        term.scroll_display(Scroll::Bottom);
    }

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::term_bg());
    let frame = render::Frame {
        painter: &painter,
        origin: inner.min,
        font,
        focused,
        preedit: &state.preedit,
    };
    let cursor_rect = frame.paint(&term);
    paint_scroll_indicator(
        &painter,
        rect,
        term.grid().display_offset(),
        term.grid().history_size(),
        grid.rows,
    );
    drop(term);

    if !send.is_empty() {
        session.write(send);
    }
    if focused {
        ui.ctx().output_mut(|o| {
            o.ime = Some(egui::output::IMEOutput {
                rect: inner,
                cursor_rect,
                should_interrupt_composition: false,
            })
        });
    }
    ui.data_mut(|d| d.insert_temp(id, state));
    out
}

fn url_at(
    term: &alacritty_terminal::Term<crate::terminal::Listener>,
    grid: &Grid,
    pos: Pos2,
) -> Option<String> {
    let (col, row, _) = grid.cell_at(pos);
    let point = viewport_to_point(term.grid().display_offset(), Point::new(row, Column(col)));
    super::link::at(term, point)
}

/// Lines to scroll while a drag is outside the grid. Positive moves into history.
fn selection_scroll(pos: Pos2, grid: &Grid) -> i32 {
    if grid.cell.y <= 0.0 {
        return 0;
    }
    let top = grid.origin.y;
    let bottom = grid.origin.y + grid.rows as f32 * grid.cell.y;
    let lines = |distance: f32| ((distance / grid.cell.y).ceil() as i32).clamp(1, 3);
    if pos.y < top {
        lines(top - pos.y)
    } else if pos.y >= bottom {
        -lines(pos.y - bottom)
    } else {
        0
    }
}

fn has_selection(term: &alacritty_terminal::Term<crate::terminal::Listener>) -> bool {
    term.selection.as_ref().is_some_and(|s| !s.is_empty())
}

/// A key that should grow the selection to the bottom instead of being typed.
fn extends_selection(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    if is_modifier_key(key) || is_clipboard_key(key, modifiers) {
        return false;
    }
    let page = matches!(key, egui::Key::PageUp | egui::Key::PageDown);
    !(page && modifiers.shift && !modifiers.ctrl)
}

fn is_modifier_key(key: egui::Key) -> bool {
    matches!(
        key,
        egui::Key::ShiftLeft
            | egui::Key::ShiftRight
            | egui::Key::ControlLeft
            | egui::Key::ControlRight
            | egui::Key::AltLeft
            | egui::Key::AltRight
            | egui::Key::SuperLeft
            | egui::Key::SuperRight
    )
}

fn is_clipboard_key(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    (modifiers.command
        && matches!(
            key,
            egui::Key::C | egui::Key::V | egui::Key::X | egui::Key::Insert
        ))
        || (modifiers.shift && matches!(key, egui::Key::Insert | egui::Key::Delete))
}

fn extend_selection_to_bottom(term: &mut alacritty_terminal::Term<crate::terminal::Listener>) {
    let Some(range) = term.selection.as_ref().and_then(|s| s.to_range(term)) else {
        return;
    };
    let end = Point::new(term.bottommost_line(), term.last_column());
    let mut selection = Selection::new(SelectionType::Simple, range.start, Side::Left);
    selection.update(end, Side::Right);
    term.selection = Some(selection);
    term.scroll_display(Scroll::Bottom);
}

fn line_above(term: &alacritty_terminal::Term<crate::terminal::Listener>) -> Option<String> {
    let grid = term.grid();
    let bottom = grid.cursor.point.line.0;
    let start = logical_start(term, bottom);
    let above = start - 1;
    if above < -(grid.history_size() as i32) {
        return None;
    }
    let text = logical_text(term, above);
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The command at the cursor, without text drawn after it.
///
/// Inline suggestions and a right-side prompt sit past the cursor. A command
/// the cursor is sitting in the middle of is still included.
fn submitted_line<T>(term: &alacritty_terminal::Term<T>) -> String {
    use alacritty_terminal::index::{Column, Line};
    use alacritty_terminal::term::cell::Flags;
    let grid = term.grid();
    let cols = grid.columns();
    let bottom = grid.cursor.point.line.0;
    let cursor_col = grid.cursor.point.column.0.min(cols);
    if cols == 0 {
        return String::new();
    }
    let start = logical_start(term, bottom);
    let mut text = String::new();
    for index in start..=bottom {
        let limit = if index == bottom { cursor_col } else { cols };
        for col in 0..limit {
            push_cell(&mut text, &grid[Line(index)][Column(col)]);
        }
    }
    if let Some(col) = cursor_col.checked_sub(1)
        && bottom >= start
    {
        let row = &grid[Line(bottom)];
        let anchor = &row[Column(col)];
        if !anchor.flags.contains(Flags::DIM) {
            let mut gap = 0;
            let mut pending = String::new();
            for col in cursor_col..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                if cell.c == ' ' {
                    gap += 1;
                    if gap >= 2 {
                        break;
                    }
                    pending.push(' ');
                    continue;
                }
                if cell.flags.contains(Flags::DIM) || cell.fg != anchor.fg {
                    break;
                }
                text.push_str(&pending);
                pending.clear();
                gap = 0;
                text.push(cell.c);
            }
        }
    }
    text.trim().to_owned()
}

fn push_cell(text: &mut String, cell: &alacritty_terminal::term::cell::Cell) {
    if !cell
        .flags
        .contains(alacritty_terminal::term::cell::Flags::WIDE_CHAR_SPACER)
    {
        text.push(cell.c);
    }
}

fn logical_text(term: &alacritty_terminal::Term<crate::terminal::Listener>, bottom: i32) -> String {
    use alacritty_terminal::index::{Column, Line};
    let grid = term.grid();
    let cols = grid.columns();
    if cols == 0 {
        return String::new();
    }
    let start = logical_start(term, bottom);
    let mut text = String::new();
    for index in start..=bottom {
        for col in 0..cols {
            let cell = &grid[Line(index)][Column(col)];
            if !cell
                .flags
                .contains(alacritty_terminal::term::cell::Flags::WIDE_CHAR_SPACER)
            {
                text.push(cell.c);
            }
        }
    }
    text
}

fn logical_start<T>(term: &alacritty_terminal::Term<T>, bottom: i32) -> i32 {
    use alacritty_terminal::index::{Column, Line};
    use alacritty_terminal::term::cell::Flags;
    let grid = term.grid();
    let cols = grid.columns();
    if cols == 0 {
        return bottom;
    }
    let min = -(grid.history_size() as i32);
    let mut start = bottom;
    while start > min {
        let prev = Line(start - 1);
        if !grid[prev][Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
            break;
        }
        start -= 1;
    }
    start
}

fn paint_scroll_indicator(
    painter: &egui::Painter,
    rect: Rect,
    offset: usize,
    history: usize,
    rows: usize,
) {
    if offset == 0 || history == 0 {
        return;
    }
    let total = (history + rows) as f32;
    let height = (rect.height() * rows as f32 / total).max(16.0);
    let top = rect.min.y + (rect.height() - height) * (1.0 - offset as f32 / history as f32);
    let x = rect.max.x - 4.0;
    painter.line_segment(
        [Pos2::new(x, top), Pos2::new(x, top + height)],
        Stroke::new(4.0, theme::SURFACE_HOVER),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        Grid {
            origin: Pos2::new(10.0, 100.0),
            cell: Vec2::new(8.0, 16.0),
            cols: 80,
            rows: 24,
        }
    }

    #[test]
    fn drag_outside_scrolls_toward_the_pointer() {
        let grid = grid();
        assert!(selection_scroll(Pos2::new(20.0, 90.0), &grid) > 0);
        assert!(selection_scroll(Pos2::new(20.0, 500.0), &grid) < 0);
        assert_eq!(selection_scroll(Pos2::new(20.0, 120.0), &grid), 0);
    }

    #[test]
    fn selection_keys_leave_clipboard_and_paging_alone() {
        let none = egui::Modifiers::NONE;
        assert!(extends_selection(egui::Key::End, none));
        assert!(extends_selection(egui::Key::A, none));
        assert!(!extends_selection(egui::Key::C, egui::Modifiers::COMMAND));
        assert!(!extends_selection(
            egui::Key::PageUp,
            egui::Modifiers::SHIFT
        ));
        assert!(!extends_selection(egui::Key::ShiftLeft, none));
    }

    fn term_from(bytes: &[u8]) -> alacritty_terminal::Term<Nop> {
        use alacritty_terminal::term::Config;
        use alacritty_terminal::vte::ansi::Processor;
        let size = crate::terminal::GridSize { cols: 80, rows: 8 };
        let mut term = alacritty_terminal::Term::new(Config::default(), &size, Nop);
        let mut parser = Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        parser.advance(&mut term, bytes);
        term
    }

    struct Nop;
    impl alacritty_terminal::event::EventListener for Nop {
        fn send_event(&self, _event: alacritty_terminal::event::Event) {}
    }

    #[test]
    fn submitted_line_stops_before_a_suggestion_or_right_prompt() {
        let cmd = "PS C:\\Users\\a> ssh pi@10.0.0.8";
        let ghost = format!("{cmd}\x1b[2mpi@10.0.0.9\x1b[0m\x1b[11D");
        assert_eq!(submitted_line(&term_from(ghost.as_bytes())), cmd);

        let right = format!("{cmd}          15:04\x1b[15D");
        assert_eq!(submitted_line(&term_from(right.as_bytes())), cmd);

        let middle = format!("{cmd}\x1b[4D");
        assert_eq!(submitted_line(&term_from(middle.as_bytes())), cmd);
    }
}
