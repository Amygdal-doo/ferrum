//! The command being typed edits like a text field (as in Warp). At the
//! shell's prompt (shell integration) Shift+arrows select in the typed
//! command instead of sending escape sequences the shell prints as `D` /
//! `C`; typing, Backspace or ⌘X replace the selection. The shell keeps the
//! line: the terminal only presses Left / Right / Backspace for it, so
//! completion, history and widgets work as before.

use crate::selection::{Cell, Selection};
use ferrumterm_protocol::{BlockId, CommandMark, Frame, Input};
use std::ops::Range;
use unicode_width::UnicodeWidthChar;

/// Most key presses one edit sends.
const MAX_PRESSES: usize = 1_000;

/// One character of the typed command and the screen cell it starts at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Char {
    pub row: u16,
    pub col: u16,
    pub ch: char,
}

/// The command being typed at a prompt. A row ending before the pane's
/// edge is followed by a `'\n'` (a line break in the shell's buffer); a
/// full row continues on the next one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedLine {
    pub chars: Vec<Char>,
    /// Characters before the shell's cursor.
    pub cursor: usize,
    /// The cell after the last character.
    end: (u16, u16),
}

/// Where a selection's moving end goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    Start,
    End,
}

/// The motion of an arrow / Home / End key with Option (`alt`) or ⌘
/// (`cmd`) held; `None` for other keys.
#[must_use]
pub fn motion(key: &str, alt: bool, cmd: bool) -> Option<Motion> {
    Some(match (key, alt, cmd) {
        ("left" | "up", _, true) | ("home", _, _) => Motion::Start,
        ("right" | "down", _, true) | ("end", _, _) => Motion::End,
        ("left", true, _) => Motion::WordLeft,
        ("right", true, _) => Motion::WordRight,
        ("left", ..) => Motion::Left,
        ("right", ..) => Motion::Right,
        ("up", ..) => Motion::Up,
        ("down", ..) => Motion::Down,
        _ => return None,
    })
}

/// The command whose prompt is up, by the shell integration's marks alone
/// (a prompt redraw may hide the cursor): `None` while a command runs, in
/// a full-screen program, or without shell integration.
#[must_use]
pub fn waiting_command(frame: &Frame) -> Option<&CommandMark> {
    if frame.alt_screen {
        return None;
    }
    frame
        .commands
        .last()
        .filter(|c| c.output.is_none() && !c.running)
}

/// The command whose prompt the shell shows while it waits for one;
/// `None` without shell integration, while a command runs, in a
/// full-screen program, or scrolled back.
#[must_use]
pub fn prompt_command(frame: &Frame) -> Option<&CommandMark> {
    if frame.alt_screen || frame.mouse || frame.display_offset != 0 {
        return None;
    }
    let cursor = frame.cursor?;
    let command = frame.commands.last()?;
    (command.output.is_none()
        && !command.running
        && (command.top..=command.bottom).contains(&cursor.row))
    .then_some(command)
}

/// The command typed in `frame`; `None` unless its shell waits for one
/// (see [`prompt_command`]). Empty when nothing was typed yet.
#[must_use]
pub fn typed_line(frame: &Frame) -> Option<TypedLine> {
    let command = prompt_command(frame)?;
    let cursor = frame.cursor?;
    let Some((first_row, first_col)) = command.input else {
        return Some(TypedLine {
            chars: Vec::new(),
            cursor: 0,
            end: (cursor.row, cursor.col),
        });
    };
    let last_row = command
        .bottom
        .min(frame.rows.saturating_sub(1))
        .max(cursor.row);
    // Each row's characters from where typing starts, trailing blanks cut
    // (but not those before the cursor), and the column after them.
    let mut rows: Vec<Row> = Vec::new();
    for row in first_row..=last_row {
        let from = if row == first_row { first_col } else { 0 };
        // A right prompt after the command line is not part of it.
        let mut chars: Vec<(u16, char)> = row_chars(frame, row)
            .into_iter()
            .filter(|(col, _)| *col >= from && command.input_end.is_none_or(|e| (row, *col) < e))
            .collect();
        let keep = if row == cursor.row { cursor.col } else { 0 };
        while chars
            .last()
            .is_some_and(|(col, ch)| ch.is_whitespace() && *col >= keep)
        {
            chars.pop();
        }
        let end = chars
            .last()
            .map_or(from, |(col, ch)| col + ch.width().unwrap_or(1) as u16);
        rows.push((row, chars, end));
    }
    while rows.len() > 1
        && rows
            .last()
            .is_some_and(|(row, chars, _)| chars.is_empty() && *row > cursor.row)
    {
        rows.pop();
    }
    let mut chars = Vec::new();
    let count = rows.len();
    for (i, (row, cells, end)) in rows.iter().enumerate() {
        chars.extend(cells.iter().map(|&(col, ch)| Char { row: *row, col, ch }));
        if i + 1 < count && *end < frame.cols {
            chars.push(Char {
                row: *row,
                col: *end,
                ch: '\n',
            });
        }
    }
    let end = rows
        .last()
        .map_or((first_row, first_col), |(row, _, end)| (*row, *end));
    let at = (cursor.row, cursor.col);
    let cursor = chars.iter().filter(|c| (c.row, c.col) < at).count();
    Some(TypedLine { chars, cursor, end })
}

/// A screen row of the typed command: its number, characters with their
/// columns, and the column after the last one.
type Row = (u16, Vec<(u16, char)>, u16);

/// Each character of screen row `row` with the column it starts at (wide
/// characters take two columns; combining marks none).
fn row_chars(frame: &Frame, row: u16) -> Vec<(u16, char)> {
    let mut out = Vec::new();
    let mut col: u16 = 0;
    for span in frame.lines.get(usize::from(row)).into_iter().flatten() {
        for ch in span.t.chars() {
            let w = ch.width().unwrap_or(0) as u16;
            if w > 0 {
                out.push((col, ch));
                col += w;
            }
        }
    }
    out
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

impl TypedLine {
    #[must_use]
    pub fn len(&self) -> usize {
        self.chars.len()
    }

    /// The cell character `i` starts at (the end for `len()`).
    fn pos(&self, i: usize) -> (u16, u16) {
        self.chars.get(i).map_or(self.end, |c| (c.row, c.col))
    }

    /// Where `motion` takes a cursor at `from`.
    #[must_use]
    pub fn target(&self, from: usize, motion: Motion) -> usize {
        let len = self.len();
        let from = from.min(len);
        let word = |i: usize| is_word(self.chars[i].ch);
        match motion {
            Motion::Left => from.saturating_sub(1),
            Motion::Right => (from + 1).min(len),
            Motion::Start => 0,
            Motion::End => len,
            Motion::WordLeft => {
                let mut i = from;
                while i > 0 && !word(i - 1) {
                    i -= 1;
                }
                while i > 0 && word(i - 1) {
                    i -= 1;
                }
                i
            }
            Motion::WordRight => {
                let mut i = from;
                while i < len && !word(i) {
                    i += 1;
                }
                while i < len && word(i) {
                    i += 1;
                }
                i
            }
            Motion::Up | Motion::Down => {
                let (row, col) = self.pos(from);
                let row = if motion == Motion::Up {
                    match row.checked_sub(1) {
                        Some(row) => row,
                        None => return 0,
                    }
                } else {
                    row + 1
                };
                if row == self.end.0 && col >= self.end.1 {
                    return len;
                }
                let on_row: Vec<usize> = (0..len).filter(|&i| self.chars[i].row == row).collect();
                match on_row.iter().rev().find(|&&i| self.chars[i].col <= col) {
                    Some(&i) => i,
                    None => match on_row.first() {
                        Some(&i) => i,
                        None if motion == Motion::Up => 0,
                        None => len,
                    },
                }
            }
        }
    }

    /// The text of characters `range`.
    #[must_use]
    pub fn text(&self, range: Range<usize>) -> String {
        self.chars[range].iter().map(|c| c.ch).collect()
    }

    /// The highlight for characters `range` of `block`'s command.
    #[must_use]
    pub fn selection(&self, block: BlockId, range: Range<usize>) -> Selection {
        let cell = |(row, col): (u16, u16)| Cell {
            row: i64::from(row),
            col,
        };
        Selection {
            block,
            anchor: cell(self.pos(range.start)),
            head: cell(self.pos(range.end)),
            exclusive: true,
        }
    }

    /// The characters a mouse selection from screen cell `anchor` to
    /// `head` (inclusive) covers, as `(anchor, head)` indices; `None`
    /// unless it lies within the typed command.
    #[must_use]
    pub fn chars_in_cells(&self, anchor: (u16, u16), head: (u16, u16)) -> Option<(usize, usize)> {
        let forward = anchor <= head;
        let (start, end) = if forward {
            (anchor, head)
        } else {
            (head, anchor)
        };
        let first = self.chars.first()?;
        if start < (first.row, first.col) {
            return None;
        }
        let from = self.chars.iter().position(|c| (c.row, c.col) >= start)?;
        let to = self.chars.iter().rposition(|c| (c.row, c.col) <= end)? + 1;
        (from < to).then_some(if forward { (from, to) } else { (to, from) })
    }
}

/// A selection in a pane's typed command, in characters. The shell's
/// cursor is at `head`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineSelection {
    pub block: BlockId,
    pub anchor: usize,
    pub head: usize,
}

impl LineSelection {
    #[must_use]
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

/// Left / Right presses moving the shell's cursor from `from` to `to`.
#[must_use]
pub fn moves(from: usize, to: usize) -> Vec<Input> {
    let (key, n) = if to < from {
        ("Left", from - to)
    } else {
        ("Right", to - from)
    };
    vec![Input::Key(key.into()); n.min(MAX_PRESSES)]
}

/// Keys deleting characters `range` with the cursor at `cursor`: to the
/// range's end, then one Backspace per character.
#[must_use]
pub fn delete(cursor: usize, range: Range<usize>) -> Vec<Input> {
    let mut keys = moves(cursor, range.end);
    keys.extend(std::iter::repeat_n(
        Input::Key("BSpace".into()),
        range.len().min(MAX_PRESSES),
    ));
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrumterm_protocol::{CommandMark, Cursor, CursorShape, Span};

    /// A prompt `~ $ ` then `rows` (the first after the prompt), the
    /// cursor at `cursor`, in a `cols`-wide pane.
    fn prompt(cols: u16, rows: &[&str], cursor: (u16, u16)) -> Frame {
        let mut lines: Vec<Vec<Span>> = rows
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let t = if i == 0 {
                    format!("~ $ {text}")
                } else {
                    (*text).to_owned()
                };
                vec![Span {
                    t,
                    ..Span::default()
                }]
            })
            .collect();
        lines.push(Vec::new());
        let typed = rows.iter().any(|r| !r.is_empty());
        Frame {
            cols,
            rows: lines.len() as u16,
            lines,
            cursor: Some(Cursor {
                row: cursor.0,
                col: cursor.1,
                shape: CursorShape::Beam,
            }),
            commands: vec![CommandMark {
                id: 1,
                starts: true,
                bottom: rows.len() as u16 - 1,
                input: typed.then_some((0, 4)),
                ..CommandMark::default()
            }],
            ..Frame::default()
        }
    }

    fn line(f: &Frame) -> TypedLine {
        typed_line(f).expect("at a prompt")
    }

    #[test]
    fn reads_the_typed_command_and_cursor() {
        let l = line(&prompt(40, &["git status"], (0, 8)));
        assert_eq!(l.text(0..l.len()), "git status");
        assert_eq!(l.cursor, 4);
        let empty = line(&prompt(40, &[""], (0, 4)));
        assert_eq!(empty.len(), 0);
        // A typed trailing space before the cursor counts.
        assert_eq!(line(&prompt(40, &["ls "], (0, 7))).len(), 3);
    }

    #[test]
    fn leaves_out_a_right_prompt() {
        let mut f = prompt(40, &["ls                         12:00"], (0, 6));
        assert_eq!(
            line(&f).text(0..line(&f).len()),
            "ls                         12:00"
        );
        f.commands[0].input_end = Some((0, 6));
        assert_eq!(line(&f).text(0..line(&f).len()), "ls");
    }

    #[test]
    fn wrapped_and_multi_line_commands() {
        // 10 columns: "~ $ abcdef" fills row 0, "gh" wraps onto row 1.
        let wrapped = line(&prompt(10, &["abcdef", "gh"], (1, 2)));
        assert_eq!(wrapped.text(0..wrapped.len()), "abcdefgh");
        assert_eq!(wrapped.cursor, 8);
        // A short row is a line break.
        let broken = line(&prompt(40, &["echo a", "b"], (1, 1)));
        assert_eq!(broken.text(0..broken.len()), "echo a\nb");
    }

    #[test]
    fn motions() {
        let l = line(&prompt(40, &["git commit -m x"], (0, 19)));
        assert_eq!(l.target(15, Motion::Left), 14);
        assert_eq!(l.target(15, Motion::Right), 15);
        assert_eq!(l.target(15, Motion::WordLeft), 14);
        assert_eq!(l.target(14, Motion::WordLeft), 12);
        assert_eq!(l.target(12, Motion::WordLeft), 4);
        assert_eq!(l.target(0, Motion::WordRight), 3);
        assert_eq!(l.target(3, Motion::WordRight), 10);
        // One row: Up goes to the start, Down to the end.
        assert_eq!(l.target(7, Motion::Up), 0);
        assert_eq!(l.target(7, Motion::Down), 15);
        assert_eq!(l.target(7, Motion::Start), 0);
        assert_eq!(l.target(7, Motion::End), 15);
    }

    #[test]
    fn up_and_down_across_rows() {
        let l = line(&prompt(10, &["abcdef", "ghijklmnop", "qr"], (2, 2)));
        // From 'i' (row 1, col 2) up: column 2 of row 0 is the prompt, so
        // the first typed character.
        assert_eq!(l.target(8, Motion::Up), 0);
        // From "l" (row 1, col 5) up to 'b' (row 0, col 5).
        assert_eq!(l.target(11, Motion::Up), 1);
        // From 'h' (row 1, col 1) down to 'r' (row 2, col 1).
        assert_eq!(l.target(7, Motion::Down), 17);
        // From 'p' (row 1, col 9) down past the end of "qr": the end.
        assert_eq!(l.target(15, Motion::Down), 18);
    }

    #[test]
    fn keys_for_moves_and_deletes() {
        let key = |k: &str| Input::Key(k.into());
        assert_eq!(moves(5, 3), vec![key("Left"), key("Left")]);
        assert_eq!(moves(3, 4), vec![key("Right")]);
        assert!(moves(2, 2).is_empty());
        // Cursor at 2, delete 2..5: right 3, backspace 3.
        let keys = delete(2, 2..5);
        assert_eq!(keys.len(), 6);
        assert_eq!(keys[2], key("Right"));
        assert_eq!(keys[3], key("BSpace"));
    }

    #[test]
    fn mouse_cells_to_characters() {
        let l = line(&prompt(40, &["git status"], (0, 14)));
        // "status" dragged forwards and backwards.
        assert_eq!(l.chars_in_cells((0, 8), (0, 13)), Some((4, 10)));
        assert_eq!(l.chars_in_cells((0, 13), (0, 8)), Some((10, 4)));
        // Starting on the prompt is a plain terminal selection.
        assert_eq!(l.chars_in_cells((0, 0), (0, 6)), None);
    }

    #[test]
    fn only_at_a_prompt() {
        let f = prompt(40, &["ls"], (0, 6));
        let mut running = f.clone();
        running.commands[0].running = true;
        assert_eq!(typed_line(&running), None);
        let mut full_screen = f.clone();
        full_screen.alt_screen = true;
        assert_eq!(typed_line(&full_screen), None);
        let mut plain = f;
        plain.commands.clear();
        assert_eq!(typed_line(&plain), None);
    }

    #[test]
    fn key_motions() {
        assert_eq!(motion("left", false, false), Some(Motion::Left));
        assert_eq!(motion("left", true, false), Some(Motion::WordLeft));
        assert_eq!(motion("left", false, true), Some(Motion::Start));
        assert_eq!(motion("end", false, false), Some(Motion::End));
        assert_eq!(motion("up", false, false), Some(Motion::Up));
        assert_eq!(motion("a", false, false), None);
    }
}
