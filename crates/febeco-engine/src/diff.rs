//! Difference between two snapshots.

use std::collections::HashMap;

use febeco_contracts::{DiffSummary, SnapshotNode};

const SAMPLES: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredDelta {
    pub url_changed: bool,
    pub new_url: String,
    pub new_document: bool,
    pub added: Vec<SnapshotNode>,
    pub removed_refs: Vec<String>,
    pub changed: Vec<SnapshotNode>,
}

/// Match nodes by backend DOM ID within a document, ignoring ref renumbering.
pub fn structured_diff(
    before: &[SnapshotNode],
    after: &[SnapshotNode],
    old_url: &str,
    new_url: &str,
    new_document: bool,
) -> StructuredDelta {
    let NodeChanges {
        added,
        removed,
        changed,
    } = node_changes(before, after, new_document);
    StructuredDelta {
        url_changed: old_url != new_url,
        new_url: new_url.to_string(),
        new_document,
        added: added.into_iter().cloned().collect(),
        removed_refs: removed
            .into_iter()
            .map(|node| node.ref_id.clone())
            .collect(),
        changed: changed.into_iter().cloned().collect(),
    }
}

/// Render just the changed nodes. Navigation metadata remains in the delta.
pub fn render_compact_delta(delta: &StructuredDelta) -> String {
    let describe_node = |marker, node: &SnapshotNode| {
        format!("{marker} [{}] {} {:?}", node.ref_id, node.role, node.name)
    };
    let lines: Vec<_> = delta
        .added
        .iter()
        .map(|node| describe_node('+', node))
        .chain(delta.removed_refs.iter().map(|id| format!("- [{id}]")))
        .chain(delta.changed.iter().map(|node| {
            let mut line = describe_node('~', node);
            if let Some(value) = &node.value {
                line.push_str(&format!(" = {value:?}"));
            }
            line
        }))
        .collect();
    if lines.is_empty() {
        "no visible changes".to_string()
    } else {
        lines.join("\n")
    }
}

fn describe(n: &SnapshotNode) -> String {
    let mut s = format!("{} {} {:?}", n.ref_id, n.role, n.name);
    if let Some(v) = &n.value {
        s.push_str(&format!(" = {v:?}"));
    }
    s
}

fn section(label: &str, items: &[&SnapshotNode]) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    let mut listed = items
        .iter()
        .take(SAMPLES)
        .map(|n| describe(n))
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > SAMPLES {
        listed.push_str(&format!(", +{} more", items.len() - SAMPLES));
    }
    Some(format!("{label}: {listed}"))
}

struct NodeChanges<'a> {
    added: Vec<&'a SnapshotNode>,
    removed: Vec<&'a SnapshotNode>,
    changed: Vec<&'a SnapshotNode>,
}

fn node_changes<'a>(
    before: &'a [SnapshotNode],
    after: &'a [SnapshotNode],
    new_document: bool,
) -> NodeChanges<'a> {
    let mut old: HashMap<i64, &SnapshotNode> = if new_document {
        HashMap::new()
    } else {
        before.iter().map(|n| (n.backend_node_id, n)).collect()
    };
    let mut added = Vec::new();
    let mut changed = Vec::new();
    for node in after {
        match old.remove(&node.backend_node_id) {
            None => added.push(node),
            Some(prev) => {
                if (&prev.role, &prev.name, &prev.value, prev.focused)
                    != (&node.role, &node.name, &node.value, node.focused)
                {
                    changed.push(node);
                }
            }
        }
    }
    let removed = before
        .iter()
        .filter(|n| new_document || old.contains_key(&n.backend_node_id))
        .collect();
    NodeChanges {
        added,
        removed,
        changed,
    }
}

/// Nodes are matched by DOM node id. When `new_document` is set the ids of the
/// two snapshots are unrelated, so everything counts as replaced.
pub(crate) fn diff(
    before: &[SnapshotNode],
    after: &[SnapshotNode],
    old_url: &str,
    new_url: &str,
    new_document: bool,
) -> DiffSummary {
    let NodeChanges {
        added,
        removed,
        changed,
    } = node_changes(before, after, new_document);
    let url_changed = old_url != new_url;
    let mut parts = Vec::new();
    if url_changed {
        parts.push(format!("url changed to {new_url}"));
    } else if new_document {
        parts.push("page reloaded".to_string());
    }
    if new_document {
        parts.push("previous refs are invalid, take a new snapshot".to_string());
    } else {
        parts.extend(section("added", &added));
        parts.extend(section("removed", &removed));
        parts.extend(section("changed", &changed));
    }
    if parts.is_empty() {
        parts.push("no visible changes".to_string());
    }

    DiffSummary {
        url_changed,
        new_url: new_url.to_string(),
        added_nodes: added.len(),
        removed_nodes: removed.len(),
        changed_nodes: changed.len(),
        summary: parts.join("; "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: i64, name: &str) -> SnapshotNode {
        SnapshotNode {
            ref_id: format!("e{id}"),
            role: "button".into(),
            name: name.into(),
            value: None,
            focused: false,
            backend_node_id: id,
        }
    }

    #[test]
    fn counts_added_removed_changed() {
        let before = [node(1, "a"), node(2, "b"), node(3, "c")];
        let after = [node(1, "a"), node(2, "B"), node(4, "d")];
        let d = diff(&before, &after, "u", "u", false);
        assert_eq!((d.added_nodes, d.removed_nodes, d.changed_nodes), (1, 1, 1));
        assert!(!d.url_changed);
        assert!(
            d.summary.contains("added: e4 button \"d\""),
            "{}",
            d.summary
        );
        assert!(d.summary.contains("removed: e3"), "{}", d.summary);
        assert!(d.summary.contains("changed: e2"), "{}", d.summary);
    }

    #[test]
    fn identical_snapshots() {
        let nodes = [node(1, "a")];
        let d = diff(&nodes, &nodes, "u", "u", false);
        assert_eq!((d.added_nodes, d.removed_nodes, d.changed_nodes), (0, 0, 0));
        assert_eq!(d.summary, "no visible changes");
    }

    #[test]
    fn focus_change_counts() {
        let mut focused = node(1, "a");
        focused.focused = true;
        let d = diff(&[node(1, "a")], &[focused], "u", "u", false);
        assert_eq!(d.changed_nodes, 1);
    }

    #[test]
    fn new_document_replaces_everything_even_with_reused_ids() {
        let nodes = [node(1, "a"), node(2, "b")];
        let d = diff(&nodes, &nodes, "u1", "u2", true);
        assert_eq!((d.added_nodes, d.removed_nodes, d.changed_nodes), (2, 2, 0));
        assert!(d.url_changed);
        assert_eq!(d.new_url, "u2");
    }

    #[test]
    fn hash_navigation_changes_url_only() {
        let nodes = [node(1, "a")];
        let d = diff(&nodes, &nodes, "u", "u#x", false);
        assert!(d.url_changed);
        assert_eq!(d.added_nodes + d.removed_nodes, 0);
    }

    #[test]
    fn top_insertion_and_ref_renumbering_produce_one_line() {
        let before: Vec<_> = (1..=500).map(|id| node(id, "original")).collect();
        let mut inserted = node(501, "inserted");
        inserted.ref_id = "e1".into();
        inserted.value = Some("initial".into());
        let after: Vec<_> = std::iter::once(inserted)
            .chain(before.iter().cloned().enumerate().map(|(i, mut node)| {
                node.ref_id = format!("e{}", i + 2);
                node
            }))
            .collect();
        let delta = structured_diff(&before, &after, "u", "u", false);
        assert_eq!(delta.added[0].backend_node_id, 501);
        assert_eq!(delta.added[0].value.as_deref(), Some("initial"));
        assert!(delta.removed_refs.is_empty());
        assert!(delta.changed.is_empty());
        assert_eq!(render_compact_delta(&delta), "+ [e1] button \"inserted\"");
    }

    #[test]
    fn structured_delta_preserves_refs_values_focus_and_navigation_metadata() {
        let before = [node(1, "a"), node(2, "b")];
        let mut changed = node(2, "b");
        changed.ref_id = "e1".into();
        changed.value = Some("new\nvalue".into());
        changed.focused = true;
        let delta = structured_diff(&before, &[changed], "u", "u#x", false);
        assert!(delta.url_changed);
        assert_eq!(delta.new_url, "u#x");
        assert!(!delta.new_document);
        assert!(delta.added.is_empty());
        assert_eq!(delta.removed_refs, ["e1"]);
        assert!(delta.changed[0].focused);
        assert_eq!(
            render_compact_delta(&delta),
            "- [e1]\n~ [e1] button \"b\" = \"new\\nvalue\""
        );
        let same = structured_diff(&before, &before, "u", "v", false);
        assert_eq!(render_compact_delta(&same), "no visible changes");

        let reload = structured_diff(&before, &before, "u", "u", true);
        assert!(reload.new_document);
        assert!(!reload.url_changed);
        assert_eq!(reload.added.len(), 2);
        assert_eq!(reload.removed_refs, ["e1", "e2"]);
        assert!(reload.changed.is_empty());
    }
}
