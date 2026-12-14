//! Call and type hierarchies: the items `prepareCallHierarchy` /
//! `prepareTypeHierarchy` answer with, the calls or types one level
//! below an item, and the tree the hierarchy panel shows (filled in
//! lazily as nodes are expanded). Parsed leniently, like [`super::types`].

use serde_json::{Value, json};

use super::position::LspRange;

/// Which way the tree grows from the symbol at the caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HierarchyKind {
    /// Who calls this function.
    IncomingCalls,
    /// What this function calls.
    OutgoingCalls,
    /// What this type extends or implements.
    Supertypes,
    /// What extends or implements this type.
    Subtypes,
}

impl HierarchyKind {
    pub fn is_calls(self) -> bool {
        matches!(self, Self::IncomingCalls | Self::OutgoingCalls)
    }

    /// The server capability that must be on.
    pub fn capability(self) -> &'static str {
        if self.is_calls() {
            "callHierarchyProvider"
        } else {
            "typeHierarchyProvider"
        }
    }

    /// The request that finds the item(s) at a position.
    pub fn prepare_method(self) -> &'static str {
        if self.is_calls() {
            "textDocument/prepareCallHierarchy"
        } else {
            "textDocument/prepareTypeHierarchy"
        }
    }

    /// The request for one level below an item.
    pub fn children_method(self) -> &'static str {
        match self {
            Self::IncomingCalls => "callHierarchy/incomingCalls",
            Self::OutgoingCalls => "callHierarchy/outgoingCalls",
            Self::Supertypes => "typeHierarchy/supertypes",
            Self::Subtypes => "typeHierarchy/subtypes",
        }
    }

    /// The other direction over the same items.
    pub fn flipped(self) -> Self {
        match self {
            Self::IncomingCalls => Self::OutgoingCalls,
            Self::OutgoingCalls => Self::IncomingCalls,
            Self::Supertypes => Self::Subtypes,
            Self::Subtypes => Self::Supertypes,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::IncomingCalls => "Incoming Calls",
            Self::OutgoingCalls => "Outgoing Calls",
            Self::Supertypes => "Supertypes",
            Self::Subtypes => "Subtypes",
        }
    }
}

/// A `CallHierarchyItem` or `TypeHierarchyItem` (same shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyItem {
    pub name: String,
    /// `SymbolKind` number.
    pub kind: u64,
    pub detail: Option<String>,
    pub uri: String,
    pub range: LspRange,
    /// The name's range: where a jump lands.
    pub selection_range: LspRange,
    /// The item as sent, passed back in the follow-up requests.
    pub raw: Value,
}

impl HierarchyItem {
    fn parse(value: &Value) -> Option<Self> {
        let range: LspRange = serde_json::from_value(value["range"].clone()).ok()?;
        let selection_range = serde_json::from_value(value["selectionRange"].clone())
            .ok()
            .unwrap_or(range);
        Some(Self {
            name: value["name"].as_str()?.to_string(),
            kind: value["kind"].as_u64().unwrap_or(0),
            detail: value["detail"]
                .as_str()
                .filter(|d| !d.is_empty())
                .map(str::to_string),
            uri: value["uri"].as_str()?.to_string(),
            range,
            selection_range,
            raw: value.clone(),
        })
    }

    /// Params for [`HierarchyKind::children_method`].
    pub fn children_params(&self) -> Value {
        json!({ "item": self.raw })
    }
}

/// The answer to a prepare request: `Item[]` or `null`.
pub fn parse_hierarchy_items(value: &Value) -> Vec<HierarchyItem> {
    value
        .as_array()
        .map(|items| items.iter().filter_map(HierarchyItem::parse).collect())
        .unwrap_or_default()
}

/// One item below another, with the call sites for calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyChild {
    pub item: HierarchyItem,
    /// Incoming: the calls inside `item` (in its file). Outgoing: the
    /// calls inside the parent (in the parent's file). Empty for types.
    pub from_ranges: Vec<LspRange>,
}

/// The answer to a children request: `{from, fromRanges}[]` for incoming
/// calls, `{to, fromRanges}[]` for outgoing calls, `Item[]` for types.
pub fn parse_hierarchy_children(kind: HierarchyKind, value: &Value) -> Vec<HierarchyChild> {
    let Some(entries) = value.as_array() else {
        return Vec::new();
    };
    let key = match kind {
        HierarchyKind::IncomingCalls => Some("from"),
        HierarchyKind::OutgoingCalls => Some("to"),
        _ => None,
    };
    entries
        .iter()
        .filter_map(|entry| {
            let Some(key) = key else {
                return Some(HierarchyChild {
                    item: HierarchyItem::parse(entry)?,
                    from_ranges: Vec::new(),
                });
            };
            let mut from_ranges: Vec<LspRange> = entry["fromRanges"]
                .as_array()
                .map(|r| {
                    r.iter()
                        .filter_map(|r| serde_json::from_value(r.clone()).ok())
                        .collect()
                })
                .unwrap_or_default();
            from_ranges.sort_by_key(|r| r.start);
            Some(HierarchyChild {
                item: HierarchyItem::parse(&entry[key])?,
                from_ranges,
            })
        })
        .collect()
}

/// Short tag for a `SymbolKind`.
pub fn symbol_kind_label(kind: u64) -> &'static str {
    match kind {
        1 => "file",
        2 => "module",
        3 => "namespace",
        4 => "package",
        5 => "class",
        6 => "method",
        7 => "property",
        8 => "field",
        9 => "new",
        10 => "enum",
        11 => "interface",
        12 => "fn",
        13 => "var",
        14 => "const",
        22 => "variant",
        23 => "struct",
        24 => "event",
        25 => "operator",
        26 => "type",
        _ => "symbol",
    }
}

// ----- The tree -------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyNode {
    pub item: HierarchyItem,
    pub from_ranges: Vec<LspRange>,
    /// Uri the `from_ranges` are in.
    pub from_uri: Option<String>,
    pub depth: usize,
    pub parent: Option<usize>,
    /// `None` until asked for.
    pub children: Option<Vec<usize>>,
    pub expanded: bool,
}

impl HierarchyNode {
    /// Not loaded yet, or loaded with something below.
    pub fn may_have_children(&self) -> bool {
        self.children.as_ref().is_none_or(|c| !c.is_empty())
    }
}

/// What expanding a node needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expand {
    /// Ask the server for this node's children, then [`HierarchyTree::set_children`].
    Load(usize),
    /// Shown or hidden from what is known.
    Done,
}

/// The tree under the item(s) at the caret, as a flat list of nodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyTree {
    pub kind: HierarchyKind,
    pub nodes: Vec<HierarchyNode>,
    pub roots: Vec<usize>,
    /// Index into [`Self::visible`].
    pub selected: usize,
}

impl HierarchyTree {
    pub fn new(kind: HierarchyKind, items: Vec<HierarchyItem>) -> Self {
        let nodes: Vec<HierarchyNode> = items
            .into_iter()
            .map(|item| HierarchyNode {
                item,
                from_ranges: Vec::new(),
                from_uri: None,
                depth: 0,
                parent: None,
                children: None,
                expanded: false,
            })
            .collect();
        Self {
            kind,
            roots: (0..nodes.len()).collect(),
            nodes,
            selected: 0,
        }
    }

    /// The same root items, growing the other way.
    pub fn flipped(&self) -> Self {
        let items = self
            .roots
            .iter()
            .map(|&r| self.nodes[r].item.clone())
            .collect();
        Self::new(self.kind.flipped(), items)
    }

    /// Node indices in display order (children of expanded nodes).
    pub fn visible(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack: Vec<usize> = self.roots.iter().rev().copied().collect();
        while let Some(node) = stack.pop() {
            out.push(node);
            let n = &self.nodes[node];
            if n.expanded
                && let Some(children) = &n.children
            {
                stack.extend(children.iter().rev());
            }
        }
        out
    }

    pub fn selected_node(&self) -> Option<usize> {
        self.visible().get(self.selected).copied()
    }

    /// Fills in a node's children (from a children request) and opens it.
    pub fn set_children(&mut self, node: usize, children: Vec<HierarchyChild>) {
        let Some(parent) = self.nodes.get(node) else {
            return;
        };
        let depth = parent.depth + 1;
        let parent_uri = parent.item.uri.clone();
        let outgoing = self.kind == HierarchyKind::OutgoingCalls;
        let mut ids = Vec::with_capacity(children.len());
        for child in children {
            let from_uri = if child.from_ranges.is_empty() {
                None
            } else if outgoing {
                Some(parent_uri.clone())
            } else {
                Some(child.item.uri.clone())
            };
            ids.push(self.nodes.len());
            self.nodes.push(HierarchyNode {
                item: child.item,
                from_ranges: child.from_ranges,
                from_uri,
                depth,
                parent: Some(node),
                children: None,
                expanded: false,
            });
        }
        self.nodes[node].children = Some(ids);
        self.nodes[node].expanded = true;
    }

    /// Opens or closes a node; says when its children must be loaded first.
    pub fn toggle(&mut self, node: usize) -> Expand {
        let Some(n) = self.nodes.get_mut(node) else {
            return Expand::Done;
        };
        if n.children.is_none() {
            return Expand::Load(node);
        }
        n.expanded = !n.expanded;
        Expand::Done
    }

    /// Right arrow: opens the selected node, or steps into it if open.
    pub fn expand_selected(&mut self) -> Expand {
        let Some(node) = self.selected_node() else {
            return Expand::Done;
        };
        let n = &self.nodes[node];
        match (&n.children, n.expanded) {
            (None, _) => Expand::Load(node),
            (Some(c), true) if !c.is_empty() => {
                self.selected += 1;
                Expand::Done
            }
            (Some(_), _) => {
                self.nodes[node].expanded = true;
                Expand::Done
            }
        }
    }

    /// Left arrow: closes the selected node, or selects its parent.
    pub fn collapse_selected(&mut self) {
        let Some(node) = self.selected_node() else {
            return;
        };
        let n = &self.nodes[node];
        if n.expanded && n.may_have_children() {
            self.nodes[node].expanded = false;
        } else if let Some(parent) = self.nodes[node].parent
            && let Some(row) = self.visible().iter().position(|&n| n == parent)
        {
            self.selected = row;
        }
    }

    /// Moves the selection by `delta` rows, stopping at the ends.
    pub fn select_by(&mut self, delta: isize) {
        let count = self.visible().len();
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, count as isize - 1) as usize;
    }

    /// Where opening a node goes: the call site for incoming calls (in the
    /// caller), the declaration otherwise.
    pub fn target(&self, node: usize) -> Option<(String, LspRange)> {
        let n = self.nodes.get(node)?;
        if self.kind == HierarchyKind::IncomingCalls
            && let (Some(uri), Some(range)) = (&n.from_uri, n.from_ranges.first())
        {
            return Some((uri.clone(), *range));
        }
        Some((n.item.uri.clone(), n.item.selection_range))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::position::Position;

    fn range(l0: u32, c0: u32, l1: u32, c1: u32) -> Value {
        json!({"start": {"line": l0, "character": c0}, "end": {"line": l1, "character": c1}})
    }

    fn item(name: &str, uri: &str, line: u32) -> Value {
        json!({"name": name, "kind": 12, "uri": uri, "detail": "fn()",
               "range": range(line, 0, line + 2, 1), "selectionRange": range(line, 3, line, 3 + name.len() as u32),
               "data": {"id": name}})
    }

    fn child(name: &str, line: u32) -> HierarchyChild {
        HierarchyChild {
            item: HierarchyItem::parse(&item(name, "file:///b.rs", line)).expect("item"),
            from_ranges: vec![LspRange {
                start: Position::new(line + 1, 4),
                end: Position::new(line + 1, 8),
            }],
        }
    }

    #[test]
    fn kinds_pick_methods_and_flip() {
        let incoming = HierarchyKind::IncomingCalls;
        assert_eq!(
            incoming.prepare_method(),
            "textDocument/prepareCallHierarchy"
        );
        assert_eq!(incoming.children_method(), "callHierarchy/incomingCalls");
        assert_eq!(incoming.flipped(), HierarchyKind::OutgoingCalls);
        assert_eq!(incoming.capability(), "callHierarchyProvider");
        let subtypes = HierarchyKind::Subtypes;
        assert_eq!(
            subtypes.prepare_method(),
            "textDocument/prepareTypeHierarchy"
        );
        assert_eq!(subtypes.children_method(), "typeHierarchy/subtypes");
        assert_eq!(subtypes.flipped().flipped(), subtypes);
        assert!(!subtypes.is_calls());
    }

    #[test]
    fn parses_items_and_keeps_them_for_follow_ups() {
        let items = parse_hierarchy_items(&json!([
            item("helper", "file:///a.rs", 0),
            {"name": "no uri", "range": range(0, 0, 0, 1)},
            {"name": "bare", "uri": "file:///c.rs", "range": range(4, 0, 4, 9), "detail": ""}
        ]));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "helper");
        assert_eq!(symbol_kind_label(items[0].kind), "fn");
        assert_eq!(items[0].selection_range.start, Position::new(0, 3));
        assert_eq!(items[0].children_params()["item"]["data"]["id"], "helper");
        // No selectionRange: the whole range; empty detail: none.
        assert_eq!(items[1].selection_range, items[1].range);
        assert_eq!(items[1].detail, None);
        assert!(parse_hierarchy_items(&Value::Null).is_empty());
    }

    #[test]
    fn parses_calls_both_ways_and_types() {
        let incoming = parse_hierarchy_children(
            HierarchyKind::IncomingCalls,
            &json!([{"from": item("main", "file:///a.rs", 5),
                     "fromRanges": [range(7, 4, 7, 10), range(6, 4, 6, 10)]}]),
        );
        assert_eq!(incoming[0].item.name, "main");
        // Call sites in order.
        assert_eq!(incoming[0].from_ranges[0].start, Position::new(6, 4));
        let outgoing = parse_hierarchy_children(
            HierarchyKind::OutgoingCalls,
            &json!([{"to": item("leaf", "file:///b.rs", 1), "fromRanges": []}, {"bogus": 1}]),
        );
        assert_eq!(outgoing.len(), 1);
        assert_eq!(outgoing[0].item.name, "leaf");
        let types = parse_hierarchy_children(
            HierarchyKind::Supertypes,
            &json!([item("Base", "file:///t.ts", 0)]),
        );
        assert_eq!(types[0].item.name, "Base");
        assert!(types[0].from_ranges.is_empty());
    }

    #[test]
    fn tree_loads_lazily_and_walks_with_arrows() {
        let root = HierarchyItem::parse(&item("helper", "file:///a.rs", 0)).expect("item");
        let mut tree = HierarchyTree::new(HierarchyKind::IncomingCalls, vec![root]);
        assert_eq!(tree.visible(), vec![0]);
        assert!(tree.nodes[0].may_have_children());
        assert_eq!(tree.toggle(0), Expand::Load(0));
        tree.set_children(0, vec![child("main", 4), child("other", 10)]);
        assert_eq!(tree.visible(), vec![0, 1, 2]);
        assert_eq!(tree.nodes[1].depth, 1);
        // Down twice stops at the end; right on an unloaded node loads it.
        tree.select_by(1);
        tree.select_by(5);
        assert_eq!(tree.selected_node(), Some(2));
        assert_eq!(tree.expand_selected(), Expand::Load(2));
        tree.set_children(2, Vec::new());
        assert!(!tree.nodes[2].may_have_children());
        // Left on a leaf selects the parent; left again closes it.
        tree.collapse_selected();
        assert_eq!(tree.selected_node(), Some(0));
        tree.collapse_selected();
        assert_eq!(tree.visible(), vec![0]);
        // Right reopens from what is known, then steps in.
        assert_eq!(tree.expand_selected(), Expand::Done);
        assert_eq!(tree.visible().len(), 3);
        tree.expand_selected();
        assert_eq!(tree.selected_node(), Some(1));
        assert_eq!(tree.toggle(0), Expand::Done);
        assert_eq!(tree.visible(), vec![0]);
    }

    #[test]
    fn targets_are_call_sites_for_callers() {
        let root = HierarchyItem::parse(&item("helper", "file:///a.rs", 0)).expect("item");
        let mut tree = HierarchyTree::new(HierarchyKind::IncomingCalls, vec![root.clone()]);
        tree.set_children(0, vec![child("main", 4)]);
        // The root: its name; a caller: where it calls.
        assert_eq!(
            tree.target(0),
            Some(("file:///a.rs".to_string(), root.selection_range))
        );
        let (uri, at) = tree.target(1).expect("target");
        assert_eq!(uri, "file:///b.rs");
        assert_eq!(at.start, Position::new(5, 4));
        // Outgoing: the callee's declaration; the call sites are in the parent.
        let mut out = tree.flipped();
        assert_eq!(out.kind, HierarchyKind::OutgoingCalls);
        assert_eq!(out.nodes.len(), 1);
        out.set_children(0, vec![child("leaf", 8)]);
        assert_eq!(out.nodes[1].from_uri.as_deref(), Some("file:///a.rs"));
        let (uri, at) = out.target(1).expect("target");
        assert_eq!(uri, "file:///b.rs");
        assert_eq!(at.start, Position::new(8, 3));
    }
}
