//! The Background Agents pane, headless: its commands open the pane and
//! the launch dialog on the editor's project. (The dashboard itself is
//! tested in `ferrumagent-background-ui`.) The scheduler keeps its state in
//! a temp folder (`workspace/background_agents.rs`).

use ferrumeditor_core::tool_layout::ToolKind;
use gpui::TestAppContext;

use crate::tests::init;
use crate::workspace::Workspace;

#[gpui::test]
fn background_agents_commands_open_the_pane_and_the_dialog(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    init(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.set_root(root.clone(), window, cx));
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |w, _| w.background_agents().is_none()));

    workspace.update_in(cx, |w, window, cx| {
        w.run_command("agents:background-dashboard", window, cx)
    });
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |w, _| w.tool_open(ToolKind::Agents)));
    let dashboard = workspace
        .read_with(cx, |w, _| w.background_agents().cloned())
        .expect("the dashboard");
    assert!(cx.debug_bounds("tool-pane-background agents").is_some());
    assert_eq!(
        dashboard.read_with(cx, |d, _| d.project().map(|p| p.to_path_buf())),
        Some(root.clone())
    );

    workspace.update_in(cx, |w, window, cx| {
        w.run_command("agents:background-new", window, cx)
    });
    cx.run_until_parked();
    assert!(dashboard.read_with(cx, |d, _| d.launch_open()));
}
