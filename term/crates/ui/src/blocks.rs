//! Command blocks on screen (shell integration: each command with its
//! output, see `Frame::commands`): which rows a pane shows above the
//! command editor, which command a row belongs to, and where ⌘↑ / ⌘↓ go. The toolbar and actions are in `view::blocks`; `paint` draws the
//! separators and marks.

use ferrumterm_protocol::{CommandInfo, CommandMark, Frame};

/// The rows a pane shows above its command editor, which takes the pane's
/// bottom: `visible` without the prompt being edited (the editor stands in
/// for it), the newest `slots` of them; scrolled back, the top `slots`.
#[must_use]
pub(crate) fn rows_above_input(frame: &Frame, visible: Vec<u16>, slots: usize) -> Vec<u16> {
    let live = frame.display_offset == 0;
    let prompt = crate::line_edit::waiting_command(frame)
        .filter(|_| live)
        .map(|c| c.top);
    let mut rows: Vec<u16> = visible
        .into_iter()
        .filter(|r| prompt.is_none_or(|top| *r < top))
        .collect();
    if live {
        rows.drain(..rows.len().saturating_sub(slots));
    } else {
        rows.truncate(slots);
    }
    rows
}

/// A blank row painted above the output of a pane whose output grows from
/// the bottom (see [`from_bottom`]); not a frame row.
pub(crate) const BLANK: u16 = u16::MAX;

/// `rows` (top to bottom, at most `slots` of them) moved to the bottom of
/// the pane, as in Warp: the empty rows after the output are dropped and as
/// many [`BLANK`] rows put before it, so the newest output sits just above
/// the editor (or the prompt). Full-screen programs and a pane scrolled
/// back are left alone.
#[must_use]
pub(crate) fn from_bottom(frame: &Frame, mut rows: Vec<u16>, slots: usize) -> Vec<u16> {
    if frame.alt_screen || frame.display_offset != 0 {
        return rows;
    }
    let cursor = frame.cursor.map(|c| c.row);
    while let Some(&last) = rows.last() {
        if Some(last) == cursor || !frame.line_text(usize::from(last)).is_empty() {
            break;
        }
        rows.pop();
    }
    let pad = slots.saturating_sub(rows.len());
    std::iter::repeat_n(BLANK, pad).chain(rows).collect()
}

/// `rows` with a [`BLANK`] row before each command's first row (but the
/// first one shown), so cards stand apart as in Warp; at most `slots` rows:
/// the newest when live, the top ones when scrolled back.
#[must_use]
pub(crate) fn space_blocks(frame: &Frame, rows: Vec<u16>, slots: usize) -> Vec<u16> {
    let starts: Vec<u16> = frame
        .commands
        .iter()
        .filter(|c| c.starts)
        .map(|c| c.top)
        .collect();
    let mut out = Vec::with_capacity(rows.len() + starts.len());
    for row in rows {
        if !out.is_empty() && starts.contains(&row) {
            out.push(BLANK);
        }
        out.push(row);
    }
    if out.len() > slots {
        if frame.display_offset == 0 && !frame.alt_screen {
            out.drain(..out.len() - slots);
        } else {
            out.truncate(slots);
        }
    }
    while out.first() == Some(&BLANK) {
        out.remove(0);
    }
    out
}

/// The command frame row `row` belongs to.
#[must_use]
pub(crate) fn at_row(frame: &Frame, row: u16) -> Option<&CommandMark> {
    frame
        .commands
        .iter()
        .find(|c| (c.top..=c.bottom).contains(&row))
}

/// Whether a command failed (a known non-zero exit code).
#[must_use]
pub(crate) fn failed(c: &CommandMark) -> bool {
    c.exit.is_some_and(|code| code != 0)
}

/// Which way ⌘↑ / ⌘↓ go, or which end of a command (its ⋮ menu) to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Jump {
    Previous,
    Next,
    /// Command `id`'s first line at the top of the screen.
    Top(u64),
    /// Command `id`'s last line at the bottom of the screen.
    Bottom(u64),
}

/// Where ⌘↑ / ⌘↓ go from `frame`'s view of `commands`: the command to
/// show at the top of the screen, and the lines to scroll there
/// (`Request::Scroll`). ⌘↑ goes to the nearest command starting above the
/// top row; ⌘↓ to the next one below it, or back to the bottom after the
/// last; `Top` / `Bottom` to either end of one command, `shown` being the
/// rows not under the command editor.
#[must_use]
pub(crate) fn jump(
    frame: &Frame,
    commands: &[CommandInfo],
    to: Jump,
    shown: u16,
) -> Option<(Option<u64>, i32)> {
    let history = i64::from(frame.history);
    let offset = i64::from(frame.display_offset);
    let top = history - offset;
    let target = match to {
        Jump::Previous => commands.iter().rev().find(|c| i64::from(c.line) < top),
        Jump::Next => commands.iter().find(|c| i64::from(c.line) > top),
        Jump::Top(id) | Jump::Bottom(id) => commands.iter().find(|c| c.id == id),
    };
    let (id, want) = match (target, to) {
        (Some(c), Jump::Bottom(_)) => {
            let first = i64::from(c.end_line) + 1 - i64::from(shown);
            (Some(c.id), (history - first).clamp(0, history))
        }
        (Some(c), _) => (Some(c.id), (history - i64::from(c.line)).clamp(0, history)),
        (None, Jump::Next) => (None, 0),
        (None, _) => return None,
    };
    let lines = i32::try_from(want - offset).ok()?;
    (lines != 0 || id.is_some()).then_some((id, lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(id: u64, top: u16, bottom: u16, output: Option<u16>) -> CommandMark {
        CommandMark {
            id,
            top,
            bottom,
            starts: true,
            output,
            exit: Some(0),
            ..CommandMark::default()
        }
    }

    fn frame(history: u32, offset: u32, commands: Vec<CommandMark>) -> Frame {
        Frame {
            rows: 8,
            cols: 20,
            lines: vec![Vec::new(); 8],
            history,
            display_offset: offset,
            commands,
            ..Frame::default()
        }
    }

    fn info(id: u64, line: u32) -> CommandInfo {
        CommandInfo {
            id,
            line,
            output_line: Some(line + 1),
            end_line: line + 3,
            command: String::new(),
            exit: Some(0),
            running: false,
        }
    }

    #[test]
    fn rows_belong_to_their_command() {
        let mut running = mark(2, 4, 7, Some(5));
        running.running = true;
        let f = frame(0, 0, vec![mark(1, 0, 3, Some(1)), running]);
        assert_eq!(at_row(&f, 2).map(|c| c.id), Some(1));
        assert_eq!(at_row(&f, 6).map(|c| c.id), Some(2));
    }

    #[test]
    fn jumps_between_command_starts() {
        // Commands at lines 0, 10, 20 and 30; 30 lines of history, at the
        // bottom (the screen's top row is line 30).
        let commands = [info(1, 0), info(2, 10), info(3, 20), info(4, 30)];
        let bottom = frame(30, 0, Vec::new());
        assert_eq!(
            jump(&bottom, &commands, Jump::Previous, 8),
            Some((Some(3), 10))
        );
        assert_eq!(
            jump(&bottom, &commands, Jump::Next, 8),
            None,
            "already at the bottom"
        );
        // Showing line 10 at the top.
        let at_two = frame(30, 20, Vec::new());
        assert_eq!(
            jump(&at_two, &commands, Jump::Previous, 8),
            Some((Some(1), 10))
        );
        assert_eq!(
            jump(&at_two, &commands, Jump::Next, 8),
            Some((Some(3), -10))
        );
        // Past the last one: back to the bottom.
        let at_three = frame(30, 10, Vec::new());
        assert_eq!(
            jump(&at_three, &commands, Jump::Next, 8),
            Some((Some(4), -10))
        );
        let at_top = frame(30, 30, Vec::new());
        assert_eq!(jump(&at_top, &commands, Jump::Previous, 8), None);
    }

    #[test]
    fn jumps_to_either_end_of_a_command() {
        // As above; 8 rows on screen, command 2 on lines 10 to 13.
        let commands = [info(1, 0), info(2, 10), info(3, 20), info(4, 30)];
        let bottom = frame(30, 0, Vec::new());
        // Line 10 at the top: 20 lines up.
        assert_eq!(
            jump(&bottom, &commands, Jump::Top(2), 8),
            Some((Some(2), 20))
        );
        // Line 13 at the bottom (line 6 at the top): 24 lines up.
        assert_eq!(
            jump(&bottom, &commands, Jump::Bottom(2), 8),
            Some((Some(2), 24))
        );
        assert_eq!(jump(&bottom, &commands, Jump::Top(9), 8), None, "gone");
        // With 3 rows under the editor, line 13 on the 5th row (line 9 at
        // the top): 21 lines up.
        assert_eq!(
            jump(&bottom, &commands, Jump::Bottom(2), 5),
            Some((Some(2), 21))
        );
    }

    #[test]
    fn rows_above_the_editor_leave_out_the_prompt() {
        // Rows 0-4: a finished command; 5-6: the prompt, cursor on row 6.
        let mut f = frame(0, 0, vec![mark(1, 0, 4, Some(1)), mark(2, 5, 6, None)]);
        f.commands[1].exit = None;
        f.cursor = Some(ferrumterm_protocol::Cursor {
            row: 6,
            col: 2,
            shape: ferrumterm_protocol::CursorShape::Block,
        });
        let all = (0..8).collect::<Vec<u16>>();
        assert_eq!(rows_above_input(&f, all.clone(), 6), vec![0, 1, 2, 3, 4]);
        // Less room: the newest rows, right above the editor.
        assert_eq!(rows_above_input(&f, all.clone(), 3), vec![2, 3, 4]);
        // A command running: nothing is left out.
        f.commands[1].running = true;
        f.commands[1].output = Some(6);
        assert_eq!(rows_above_input(&f, all.clone(), 3), vec![5, 6, 7]);
        // Scrolled back: the top of what is shown.
        let scrolled = frame(30, 4, Vec::new());
        assert_eq!(rows_above_input(&scrolled, all, 3), vec![0, 1, 2]);
    }

    #[test]
    fn output_moves_to_the_bottom() {
        // Text on rows 0-2, the cursor on row 3, rows 4-7 empty.
        let mut f = frame(0, 0, Vec::new());
        for row in 0..3 {
            f.lines[row] = vec![ferrumterm_protocol::Span {
                t: format!("line {row}"),
                ..Default::default()
            }];
        }
        f.cursor = Some(ferrumterm_protocol::Cursor {
            row: 3,
            col: 0,
            shape: ferrumterm_protocol::CursorShape::Block,
        });
        let all = (0..8).collect::<Vec<u16>>();
        let b = BLANK;
        assert_eq!(
            from_bottom(&f, all.clone(), 8),
            vec![b, b, b, b, 0, 1, 2, 3]
        );
        // Above the editor (no cursor among the rows): just the text.
        assert_eq!(from_bottom(&f, vec![0, 1, 2], 5), vec![b, b, 0, 1, 2]);
        // A full-screen program or a pane scrolled back is left alone.
        f.alt_screen = true;
        assert_eq!(from_bottom(&f, all.clone(), 8), all);
        let scrolled = frame(30, 4, Vec::new());
        assert_eq!(from_bottom(&scrolled, all.clone(), 8), all);
    }

    #[test]
    fn cards_get_a_blank_row_between_them() {
        let f = frame(0, 0, vec![mark(1, 0, 2, Some(1)), mark(2, 3, 5, Some(4))]);
        let b = BLANK;
        let rows: Vec<u16> = (0..6).collect();
        assert_eq!(space_blocks(&f, rows.clone(), 8), vec![0, 1, 2, b, 3, 4, 5]);
        // Too many: the newest stay, no blank at the top.
        assert_eq!(space_blocks(&f, rows, 4), vec![3, 4, 5]);
    }
}
