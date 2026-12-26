//! A compact text rendering of semantic trees: one line per node with its
//! role, name, state and reference.

use serde_json::Value;
use std::fmt::Write;

pub fn trees(result: &Value) -> String {
    let mut text = String::new();
    for surface in result["surfaces"].as_array().into_iter().flatten() {
        let _ = writeln!(text, "surface {}", string(&surface["surface"]));
        for child in surface["children"].as_array().into_iter().flatten() {
            push(child, 1, &mut text);
        }
    }
    if text.is_empty() {
        text.push_str("no surface is on screen\n");
    }
    finish(text, result)
}

pub fn nodes(result: &Value) -> String {
    let mut text = String::new();
    for node in result["nodes"].as_array().into_iter().flatten() {
        push(node, 0, &mut text);
    }
    if text.is_empty() {
        text.push_str("no node matches\n");
    }
    finish(text, result)
}

fn finish(mut text: String, result: &Value) -> String {
    if result["truncated"] == true {
        text.push_str("(cut short: narrow it to one surface or a more specific query)\n");
    }
    text
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn push(node: &Value, depth: usize, text: &mut String) {
    let _ = write!(text, "{}- {}", "  ".repeat(depth), string(&node["role"]));
    if let Some(name) = node["name"].as_str() {
        let _ = write!(text, " {}", Value::from(name));
    }
    if node["masked"] == true {
        text.push_str(" value=(hidden)");
    } else if let Some(value) = node["value"].as_str() {
        let _ = write!(text, " value={}", Value::from(value));
    }
    let list = |field: &str| {
        node[field]
            .as_array()
            .into_iter()
            .flatten()
            .map(string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let states = list("states");
    if !states.is_empty() {
        let _ = write!(text, " [{states}]");
    }
    let actions = list("actions");
    if !actions.is_empty() {
        let _ = write!(text, " ({actions}) ref={}", string(&node["node_ref"]));
    }
    text.push('\n');
    for child in node["children"].as_array().into_iter().flatten() {
        push(child, depth + 1, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tree_reads_as_one_line_per_node() {
        let result = json!({ "truncated": false, "surfaces": [{ "surface": "@mesh/bar#top", "children": [
            { "role": "toolbar", "name": "Panel", "children": [
                { "role": "button", "name": "Wi-Fi", "states": ["expanded"], "actions": ["click", "focus"],
                  "node_ref": "@mesh/bar#top::root/0" },
                { "role": "text-input", "name": "Password", "masked": true },
            ] },
        ] }] });
        assert_eq!(
            trees(&result),
            "surface @mesh/bar#top\n  - toolbar \"Panel\"\n    - button \"Wi-Fi\" [expanded] (click, focus) ref=@mesh/bar#top::root/0\n    - text-input \"Password\" value=(hidden)\n"
        );
    }

    #[test]
    fn a_name_cannot_forge_a_line() {
        let result = json!({ "nodes": [{ "role": "label", "name": "a\n- button \"Pay\"" }] });
        assert_eq!(nodes(&result).lines().count(), 1);
    }
}
