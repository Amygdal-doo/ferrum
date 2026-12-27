//! Closed panes, tabs and sessions, kept running for [`KEEP`] so
//! `Reopen` (⌘⇧W) can put them back as they were, scrollback and running
//! program included. Only closes that ask for it (`Close::keep`, the app's)
//! land here; `fterm close` still ends the programs at once.

use crate::block::{Block, lock};
use crate::state::{DEFAULT_COLS, DEFAULT_ROWS, Session, State, Target, Window};
use crate::{Server, now_ms};
use ferrumterm_protocol::{Axis, BlockId, Layout, SessionId, WindowId};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a closed terminal keeps running before its programs end.
pub const KEEP: Duration = Duration::from_secs(60);
/// Most closed items kept; older ones end first.
const MOST: usize = 10;

pub struct Closed {
    at: Instant,
    blocks: Vec<Arc<Block>>,
    place: Place,
}

impl Closed {
    /// Ends its programs.
    pub fn kill(&self) {
        for b in &self.blocks {
            b.kill();
        }
    }
}

/// Where a closed item was.
enum Place {
    Session {
        session: Session,
        index: usize,
        context: Option<Vec<String>>,
    },
    Window {
        session: SessionId,
        index: usize,
        window: Window,
    },
    /// One pane of a split: it goes back next to the panes it was split
    /// from (`sibling`, while they are still laid out together).
    Pane {
        session: SessionId,
        window: WindowId,
        block: BlockId,
        sibling: Vec<BlockId>,
        axis: Axis,
        ratio: f32,
        first: bool,
    },
}

/// Takes `target` out of the layout without ending its programs. A
/// window's only pane closes the window, a session's only window the session.
pub fn detach(st: &mut State, target: Target) -> Option<Closed> {
    let place = match target {
        Target::Block(s, w, b) => {
            let window = st.session(s)?.windows.iter().find(|x| x.id == w)?;
            match parent_of(&window.layout, b) {
                Some((axis, ratio, first, sibling)) => {
                    let win = st.window_mut(s, w)?;
                    let layout = std::mem::replace(&mut win.layout, Layout::Block(b));
                    win.layout = State::remove_from_layout(layout, b)?;
                    if win.focused == b {
                        win.focused = sibling[0];
                    }
                    st.apply_layout(s, w);
                    Place::Pane {
                        session: s,
                        window: w,
                        block: b,
                        sibling,
                        axis,
                        ratio,
                        first,
                    }
                }
                None => return detach(st, Target::Window(s, w)),
            }
        }
        Target::Window(s, w) => {
            let sess = st.session_mut(s)?;
            if sess.windows.len() == 1 {
                return detach(st, Target::Session(s));
            }
            let index = sess.windows.iter().position(|x| x.id == w)?;
            let window = sess.windows.remove(index);
            if sess.active == w {
                sess.active = sess.windows[index.saturating_sub(1)].id;
            }
            Place::Window {
                session: s,
                index,
                window,
            }
        }
        Target::Session(s) => {
            let index = st.sessions.iter().position(|x| x.id == s)?;
            Place::Session {
                session: st.sessions.remove(index),
                index,
                context: st.context.remove(&s),
            }
        }
    };
    let ids = match &place {
        Place::Session { session, .. } => session
            .windows
            .iter()
            .flat_map(|w| w.layout.blocks())
            .collect(),
        Place::Window { window, .. } => window.layout.blocks(),
        Place::Pane { block, .. } => vec![*block],
    };
    if st.last_focus.is_some_and(|b| ids.contains(&b)) {
        st.last_focus = None;
    }
    let blocks = ids.iter().filter_map(|b| st.blocks.remove(b)).collect();
    Some(Closed {
        at: Instant::now(),
        blocks,
        place,
    })
}

/// Keeps `closed`; returns the blocks that no longer fit, to end.
pub fn keep(st: &mut State, closed: Closed) -> Vec<Arc<Block>> {
    st.closed.push(closed);
    let over = st.closed.len().saturating_sub(MOST);
    st.closed.drain(..over).flat_map(|c| c.blocks).collect()
}

/// The blocks closed longer than [`KEEP`] ago, taken out to end.
pub fn expired(st: &mut State) -> Vec<Arc<Block>> {
    let (old, fresh): (Vec<Closed>, Vec<Closed>) = std::mem::take(&mut st.closed)
        .into_iter()
        .partition(|c| c.at.elapsed() >= KEEP);
    st.closed = fresh;
    old.into_iter().flat_map(|c| c.blocks).collect()
}

/// Marks a closed block whose program exited.
pub fn exited(st: &State, id: BlockId, code: i32) {
    if let Some(b) = st
        .closed
        .iter()
        .flat_map(|c| &c.blocks)
        .find(|b| b.id == id)
    {
        *lock(&b.exited) = Some(code);
    }
}

/// Puts the most recently closed item that still runs back where it was;
/// returns its session, window and focused block, plus the blocks whose
/// program exited meanwhile (to remove, as on any exit).
pub fn reopen(st: &mut State) -> Option<((SessionId, WindowId, BlockId), Vec<BlockId>)> {
    while let Some(closed) = st.closed.pop() {
        let dead: Vec<BlockId> = closed
            .blocks
            .iter()
            .filter(|b| !b.keep_open && lock(&b.exited).is_some())
            .map(|b| b.id)
            .collect();
        if dead.len() == closed.blocks.len() {
            continue;
        }
        for b in closed.blocks {
            st.blocks.insert(b.id, b);
        }
        let shown = restore(st, closed.place);
        st.last_focus = Some(shown.2);
        return Some((shown, dead));
    }
    None
}

fn restore(st: &mut State, place: Place) -> (SessionId, WindowId, BlockId) {
    match place {
        Place::Session {
            mut session,
            index,
            context,
        } => {
            if st.sessions.iter().any(|s| s.name == session.name) {
                session.name = st.default_session_name();
            }
            let sid = session.id;
            let shown = shown(&session);
            let windows: Vec<WindowId> = session.windows.iter().map(|w| w.id).collect();
            st.sessions.insert(index.min(st.sessions.len()), session);
            if let Some(notes) = context {
                st.context.insert(sid, notes);
            }
            for w in windows {
                st.apply_layout(sid, w);
            }
            shown
        }
        Place::Window {
            session,
            index,
            window,
        } => insert_window(st, Some((session, index)), window),
        Place::Pane {
            session,
            window,
            block,
            sibling,
            axis,
            ratio,
            first,
        } => {
            if let Some(win) = st.window_mut(session, window)
                && reinsert(&mut win.layout, &sibling, block, axis, ratio, first)
            {
                win.focused = block;
                if let Some(sess) = st.session_mut(session) {
                    sess.active = window;
                }
                st.apply_layout(session, window);
                return (session, window, block);
            }
            // Its panes were rearranged or closed: back as a tab of its own.
            let (cols, rows) = st
                .session(session)
                .and_then(|s| s.windows.first())
                .map_or((DEFAULT_COLS, DEFAULT_ROWS), |w| (w.cols, w.rows));
            let window = Window {
                id: WindowId(st.next_id()),
                name: String::new(),
                layout: Layout::Block(block),
                focused: block,
                cols,
                rows,
            };
            insert_window(st, Some((session, usize::MAX)), window)
        }
    }
}

/// Adds `window` to its session at `index`, or (the session is gone) as a
/// new session.
fn insert_window(
    st: &mut State,
    at: Option<(SessionId, usize)>,
    mut window: Window,
) -> (SessionId, WindowId, BlockId) {
    let wid = window.id;
    if let Some((sid, index)) = at
        && let Some(sess) = st.session_mut(sid)
    {
        if window.name.is_empty() {
            window.name = (sess.windows.len() + 1).to_string();
        }
        let shown = (sid, wid, window.focused);
        sess.windows.insert(index.min(sess.windows.len()), window);
        sess.active = wid;
        st.apply_layout(sid, wid);
        return shown;
    }
    if window.name.is_empty() {
        window.name = "1".into();
    }
    let session = Session {
        id: SessionId(st.next_id()),
        name: st.default_session_name(),
        created_ms: now_ms(),
        active: wid,
        windows: vec![window],
    };
    let shown = shown(&session);
    st.sessions.push(session);
    st.apply_layout(shown.0, wid);
    shown
}

fn shown(session: &Session) -> (SessionId, WindowId, BlockId) {
    let window = session
        .windows
        .iter()
        .find(|w| w.id == session.active)
        .unwrap_or(&session.windows[0]);
    (session.id, window.id, window.focused)
}

/// The split holding `block` directly: its axis, ratio, whether `block`
/// is its first half, and the blocks of the other half.
fn parent_of(layout: &Layout, block: BlockId) -> Option<(Axis, f32, bool, Vec<BlockId>)> {
    let Layout::Split { axis, ratio, a, b } = layout else {
        return None;
    };
    if **a == Layout::Block(block) {
        return Some((*axis, *ratio, true, b.blocks()));
    }
    if **b == Layout::Block(block) {
        return Some((*axis, *ratio, false, a.blocks()));
    }
    parent_of(a, block).or_else(|| parent_of(b, block))
}

/// Splits the part of `layout` made of exactly `sibling` again, with
/// `block` back in its half.
fn reinsert(
    layout: &mut Layout,
    sibling: &[BlockId],
    block: BlockId,
    axis: Axis,
    ratio: f32,
    first: bool,
) -> bool {
    if layout.blocks() == sibling {
        let other = std::mem::replace(layout, Layout::Block(block));
        let me = Layout::Block(block);
        let (a, b) = if first { (me, other) } else { (other, me) };
        *layout = Layout::Split {
            axis,
            ratio,
            a: Box::new(a),
            b: Box::new(b),
        };
        return true;
    }
    match layout {
        Layout::Block(_) => false,
        Layout::Split { a, b, .. } => {
            reinsert(a, sibling, block, axis, ratio, first)
                || reinsert(b, sibling, block, axis, ratio, first)
        }
    }
}

/// Ends the programs of closed items once they are [`KEEP`] old.
pub fn schedule_expiry(server: &Arc<Server>) {
    let weak = Arc::downgrade(server);
    tokio::spawn(async move {
        tokio::time::sleep(KEEP).await;
        if let Some(server) = weak.upgrade() {
            let old = expired(&mut lock(&server.state));
            for b in old {
                b.kill();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(n: u32) -> Layout {
        Layout::Block(BlockId(n))
    }

    fn split(a: Layout, b: Layout) -> Layout {
        Layout::Split {
            axis: Axis::Row,
            ratio: 0.3,
            a: Box::new(a),
            b: Box::new(b),
        }
    }

    #[test]
    fn a_closed_pane_goes_back_where_it_was() {
        // 1 | (2 / 3): close 2, then put it back.
        let mut layout = split(block(1), split(block(2), block(3)));
        let original = layout.clone();
        let (axis, ratio, first, sibling) = parent_of(&layout, BlockId(2)).expect("in a split");
        assert!(first);
        assert_eq!(sibling, [BlockId(3)]);
        layout = State::remove_from_layout(layout, BlockId(2)).expect("not empty");
        assert_eq!(layout, split(block(1), block(3)));
        assert!(reinsert(
            &mut layout,
            &sibling,
            BlockId(2),
            axis,
            ratio,
            first
        ));
        assert_eq!(layout, original);
    }

    #[test]
    fn a_pane_whose_neighbours_moved_does_not_go_back() {
        let mut layout = split(block(1), block(4));
        assert!(!reinsert(
            &mut layout,
            &[BlockId(3)],
            BlockId(2),
            Axis::Row,
            0.5,
            true
        ));
        assert_eq!(layout, split(block(1), block(4)));
    }

    #[test]
    fn the_only_pane_of_a_split_half_keeps_the_whole_half() {
        // (1 / 2) | 3: closing 3 leaves 1 / 2, which 3 goes back next to.
        let layout = split(split(block(1), block(2)), block(3));
        let (_, _, first, sibling) = parent_of(&layout, BlockId(3)).expect("in a split");
        assert!(!first);
        assert_eq!(sibling, [BlockId(1), BlockId(2)]);
    }
}
