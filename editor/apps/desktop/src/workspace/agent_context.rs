//! Context for the Agent pane from the editor: `@#name` symbols (a
//! language server's `workspace/symbol`, else the project's tree-sitter
//! outline), "Fix with Agent" / "Add to Chat" in the code action menu for
//! the problem under the caret, and *Agents: Manage Docs* (the project's
//! `.ferrum/docs.toml`, mentioned as `@docs:<name>`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ferrum_ui::prelude::*;
use ferrumagent_ui::SymbolSearch;
use ferrumagent_ui::core::docs;
use ferrumeditor_core::outline::{ProjectOutline, parse_workspace_symbols, widen_to_definitions};
use ferrumeditor_core::tool_layout::ToolKind;

use super::Workspace;
use crate::editor::EditorView;
use crate::picker::PickerItem;

/// Code action menu payloads.
pub(super) const FIX_WITH_AGENT: &str = "agent:fix";
pub(super) const ADD_TO_CHAT: &str = "agent:add";

/// Longest wait for a language server's symbols before the outline.
const SYMBOL_TIMEOUT: Duration = Duration::from_millis(1500);
/// Symbols handed to the picker (it ranks and shows the best).
const SYMBOL_CANDIDATES: usize = 60;

/// `@#name` for the chat of `root`.
pub(super) fn symbol_search(root: PathBuf) -> SymbolSearch {
    let outline = Arc::new(ProjectOutline::new(root.clone()));
    std::rc::Rc::new(move |query: String, cx: &mut App| {
        let clients = crate::lsp_store::LspStore::global(cx)
            .map(|store| store.read(cx).workspace_symbol_clients(&root))
            .unwrap_or_default();
        let root = root.clone();
        let outline = outline.clone();
        let task = ferrumagent_ui::core::runtime::handle().spawn(async move {
            let canonical = root.canonicalize().ok().filter(|c| *c != root);
            let mut hits = Vec::new();
            for client in clients {
                let request = client.request(
                    "workspace/symbol",
                    serde_json::json!({ "query": query.clone() }),
                );
                if let Ok(Ok(value)) = tokio::time::timeout(SYMBOL_TIMEOUT, request).await {
                    hits.extend(parse_workspace_symbols(&value, &root));
                    if let Some(canonical) = &canonical {
                        hits.extend(parse_workspace_symbols(&value, canonical));
                    }
                }
            }
            tokio::task::spawn_blocking(move || {
                if hits.is_empty() {
                    outline.search(&query, SYMBOL_CANDIDATES)
                } else {
                    widen_to_definitions(&mut hits, outline.root());
                    hits
                }
            })
            .await
            .unwrap_or_default()
        });
        Box::pin(async move { task.await.unwrap_or_default() })
    })
}

impl Workspace {
    /// The agent's rows in the code action menu, when a problem is under
    /// `editor`'s selection.
    pub(super) fn agent_problem_items(
        &self,
        editor: &Entity<EditorView>,
        cx: &App,
    ) -> Vec<PickerItem> {
        let Some(problem) = editor.read(cx).problem_for_agent(self.root.as_deref()) else {
            return Vec::new();
        };
        let detail = problem.summary();
        vec![
            PickerItem::new("Fix with Agent", detail.clone(), FIX_WITH_AGENT),
            PickerItem::new("Add to Chat", detail, ADD_TO_CHAT),
        ]
    }

    /// Runs a code action menu row of the agent's; false for other rows.
    pub(super) fn run_agent_problem(
        &mut self,
        editor: &Entity<EditorView>,
        payload: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if payload != FIX_WITH_AGENT && payload != ADD_TO_CHAT {
            return false;
        }
        let Some(problem) = editor.read(cx).problem_for_agent(self.root.as_deref()) else {
            self.info("The problem is gone", cx);
            return true;
        };
        if self.root.is_none() {
            self.info("Open a folder to use the agent (⌘⇧O)", cx);
            return true;
        }
        self.open_tool(ToolKind::Agent, window, cx);
        if let Some(chat) = self.tools.chat.clone() {
            chat.update(cx, |chat, cx| {
                if payload == FIX_WITH_AGENT {
                    chat.fix_problem(&problem, window, cx);
                } else {
                    chat.add_problem(&problem, window, cx);
                }
            });
        }
        true
    }

    /// *Agents: Manage Docs*: opens the project's `.ferrum/docs.toml`
    /// (created with an example when missing).
    pub(super) fn manage_docs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            self.info(
                "Open a folder to list documentation for its agent (⌘⇧O)",
                cx,
            );
            return;
        };
        let path = docs::file(&root);
        if !path.exists() {
            let created = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&path, docs::HEADER));
            if let Err(error) = created {
                self.error(format!("Couldn't create {}: {error}", docs::DOCS_FILE), cx);
                return;
            }
        }
        self.open_file(&path, window, cx);
        self.info(
            "Add [[docs]] entries (name, url); mention them in the chat as @docs:<name>",
            cx,
        );
    }
}
