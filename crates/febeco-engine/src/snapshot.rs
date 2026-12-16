//! Compresses the accessibility tree (or the DOM fallback) and assigns ref ids.

use std::collections::{HashMap, HashSet};

use febeco_contracts::SnapshotNode;
use serde_json::Value;

const MAX_NODES: usize = 1500;
const MAX_TEXT: usize = 200;

const INTERACTIVE_ROLES: &[&str] = &[
    "button",
    "link",
    "textbox",
    "searchbox",
    "combobox",
    "listbox",
    "option",
    "checkbox",
    "radio",
    "switch",
    "slider",
    "spinbutton",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "tab",
    "treeitem",
    "DisclosureTriangle",
];

/// Kept only when they carry a name.
const MEANINGFUL_ROLES: &[&str] = &[
    "heading",
    "image",
    "img",
    "alert",
    "alertdialog",
    "dialog",
    "status",
    "cell",
    "gridcell",
    "columnheader",
    "rowheader",
    "StaticText",
];

/// A kept element before a ref id has been assigned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawNode {
    pub role: String,
    pub name: String,
    pub value: Option<String>,
    pub focused: bool,
    pub backend_node_id: i64,
}

/// Collapses whitespace and bounds the length.
pub(crate) fn clean(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match joined.char_indices().nth(MAX_TEXT) {
        Some((cut, _)) => format!("{}…", &joined[..cut]),
        None => joined,
    }
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn property<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    node["properties"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == name)
        .map(|p| &p["value"]["value"])
}

/// Compresses the `nodes` array of `Accessibility.getFullAXTree`, in document order.
pub(crate) fn compress_ax_tree(nodes: &[Value]) -> Vec<RawNode> {
    let index: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| n["nodeId"].as_str().map(|id| (id, i)))
        .collect();
    let mut visited = vec![false; nodes.len()];
    let mut out = Vec::new();
    // Explicit stack (deep pages would overflow recursion). Each entry carries
    // the name of the closest kept ancestor, to drop duplicate text nodes.
    let mut stack: Vec<(usize, String)> = (0..nodes.len())
        .rev()
        .filter(|&i| {
            nodes[i]["parentId"]
                .as_str()
                .is_none_or(|p| !index.contains_key(p))
        })
        .map(|i| (i, String::new()))
        .collect();

    while let Some((i, ancestor_name)) = stack.pop() {
        if std::mem::replace(&mut visited[i], true) || out.len() >= MAX_NODES {
            continue;
        }
        let node = &nodes[i];
        let mut inherited = ancestor_name;
        if let Some(raw) = keep(node, &inherited) {
            if !raw.name.is_empty() {
                inherited = raw.name.clone();
            }
            out.push(raw);
        }
        if let Some(children) = node["childIds"].as_array() {
            for child in children.iter().rev() {
                if let Some(&c) = child.as_str().and_then(|id| index.get(id)) {
                    stack.push((c, inherited.clone()));
                }
            }
        }
    }
    out
}

fn keep(node: &Value, ancestor_name: &str) -> Option<RawNode> {
    if node["ignored"].as_bool().unwrap_or(false) {
        return None;
    }
    let backend_node_id = node["backendDOMNodeId"].as_i64()?;
    let role = node["role"]["value"].as_str().unwrap_or("");
    let name = clean(node["name"]["value"].as_str().unwrap_or(""));
    let focused = property(node, "focused").and_then(Value::as_bool) == Some(true);
    let focusable = property(node, "focusable").and_then(Value::as_bool) == Some(true);

    let wanted = INTERACTIVE_ROLES.contains(&role)
        || (MEANINGFUL_ROLES.contains(&role) && !name.is_empty())
        // Custom widgets built from plain elements with tabindex.
        || (focusable && !name.is_empty() && role != "RootWebArea");
    if !wanted || (role == "StaticText" && ancestor_name.contains(&name)) {
        return None;
    }

    let mut value = scalar(&node["value"]["value"]).map(|v| clean(&v));
    // Toggle state lives in properties, not in `value`.
    for state in ["checked", "pressed", "expanded", "selected"] {
        if value.is_none() {
            if let Some(v) = property(node, state).and_then(scalar) {
                value = Some(format!("{state}={v}"));
            }
        }
    }
    Some(RawNode {
        role: role.to_string(),
        name,
        value,
        focused,
        backend_node_id,
    })
}

/// Hands out `eN` ids and remembers which DOM node each one points to.
#[derive(Debug, Default)]
pub(crate) struct RefTable {
    by_ref: HashMap<String, i64>,
    by_node: HashMap<i64, String>,
    last: u64,
}

impl RefTable {
    pub fn resolve(&self, ref_id: &str) -> Option<i64> {
        self.by_ref.get(ref_id).copied()
    }

    /// Forgets all nodes. Numbering continues, so a stale ref can never
    /// silently point at a different element.
    pub fn invalidate(&mut self) {
        self.by_ref.clear();
        self.by_node.clear();
    }

    /// Restarts numbering at `e1`, for a snapshot the caller will see in full.
    pub fn reset(&mut self) {
        self.invalidate();
        self.last = 0;
    }

    /// Nodes already known keep their id; new ones get the next number.
    pub fn assign(&mut self, raw: Vec<RawNode>) -> Vec<SnapshotNode> {
        let mut seen = HashSet::new();
        raw.into_iter()
            .filter(|n| seen.insert(n.backend_node_id))
            .map(|n| {
                let ref_id = self
                    .by_node
                    .entry(n.backend_node_id)
                    .or_insert_with(|| {
                        self.last += 1;
                        format!("e{}", self.last)
                    })
                    .clone();
                self.by_ref.insert(ref_id.clone(), n.backend_node_id);
                SnapshotNode {
                    ref_id,
                    role: n.role,
                    name: n.name,
                    value: n.value,
                    focused: n.focused,
                    backend_node_id: n.backend_node_id,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ax(id: &str, parent: Option<&str>, children: &[&str], role: &str, name: &str) -> Value {
        let mut v = json!({
            "nodeId": id,
            "ignored": false,
            "role": { "value": role },
            "name": { "value": name },
            "childIds": children,
            "backendDOMNodeId": id.parse::<i64>().unwrap() * 10,
        });
        if let Some(p) = parent {
            v["parentId"] = json!(p);
        }
        v
    }

    #[test]
    fn keeps_interactive_and_meaningful_in_document_order() {
        let mut ignored = ax("3", Some("2"), &["4"], "none", "");
        ignored["ignored"] = json!(true);
        // Deliberately out of array order.
        let tree = vec![
            ax("1", None, &["2", "7", "8"], "RootWebArea", "Page"),
            ax("8", Some("1"), &[], "textbox", ""),
            ax("2", Some("1"), &["3"], "generic", ""),
            ignored,
            ax("4", Some("3"), &["5"], "button", "Save"),
            ax("5", Some("4"), &["6"], "StaticText", "Save"),
            ax("6", Some("5"), &[], "InlineTextBox", "Save"),
            ax("7", Some("1"), &[], "StaticText", "  Saved \n ok "),
        ];
        let got: Vec<(String, String)> = compress_ax_tree(&tree)
            .into_iter()
            .map(|n| (n.role, n.name))
            .collect();
        let expected = [
            ("button", "Save"),
            ("StaticText", "Saved ok"),
            ("textbox", ""),
        ]
        .map(|(r, n)| (r.to_string(), n.to_string()));
        assert_eq!(got, expected);
    }

    #[test]
    fn reads_value_focus_and_toggle_state() {
        let mut input = ax("1", None, &[], "textbox", "Email");
        input["value"] = json!({ "value": "a@b.c" });
        input["properties"] = json!([{ "name": "focused", "value": { "value": true } }]);
        let mut check = ax("2", None, &[], "checkbox", "Agree");
        check["properties"] = json!([{ "name": "checked", "value": { "value": "true" } }]);
        let got = compress_ax_tree(&[input, check]);
        assert_eq!(got[0].value.as_deref(), Some("a@b.c"));
        assert!(got[0].focused);
        assert_eq!(got[1].value.as_deref(), Some("checked=true"));
    }

    #[test]
    fn survives_cycles_and_deep_trees() {
        let cycle = vec![
            ax("1", None, &["2"], "button", "a"),
            ax("2", Some("1"), &["1"], "button", "b"),
        ];
        assert_eq!(compress_ax_tree(&cycle).len(), 2);

        let deep: Vec<Value> = (1..=50_000)
            .map(|i| {
                let child = (i + 1).to_string();
                let parent = (i - 1).to_string();
                let parent = (i > 1).then_some(parent.as_str());
                ax(&i.to_string(), parent, &[&child], "generic", "")
            })
            .collect();
        assert!(compress_ax_tree(&deep).is_empty());
    }

    #[test]
    fn truncates_long_text_on_char_boundary() {
        let long = "가".repeat(500);
        assert_eq!(clean(&long).chars().count(), MAX_TEXT + 1);
    }

    fn raw(id: i64) -> RawNode {
        RawNode {
            role: "button".into(),
            name: format!("b{id}"),
            value: None,
            focused: false,
            backend_node_id: id,
        }
    }

    #[test]
    fn refs_are_sequential_stable_and_never_recycled() {
        let mut refs = RefTable::default();
        let ids = |v: Vec<SnapshotNode>| v.into_iter().map(|n| n.ref_id).collect::<Vec<_>>();
        assert_eq!(ids(refs.assign(vec![raw(7), raw(9), raw(7)])), ["e1", "e2"]);
        // A node inserted in front does not shift existing refs.
        assert_eq!(
            ids(refs.assign(vec![raw(4), raw(7), raw(9)])),
            ["e3", "e1", "e2"]
        );
        assert_eq!(refs.resolve("e2"), Some(9));
        refs.invalidate();
        assert_eq!(refs.resolve("e2"), None);
        assert_eq!(ids(refs.assign(vec![raw(9)])), ["e4"]);
        refs.reset();
        assert_eq!(ids(refs.assign(vec![raw(9)])), ["e1"]);
    }
}
