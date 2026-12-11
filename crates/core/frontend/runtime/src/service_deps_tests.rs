use super::*;

#[test]
fn shared_and_repeated_reads_resolve_to_distinct_nodes() {
    let mut root = WidgetNode::new("column");
    let mut child = WidgetNode::new("text");
    let reading = ("audio".to_owned(), "percent".to_owned());
    root.service_field_reads.push(reading.clone());
    child.service_field_reads.push(reading.clone());
    child.service_field_reads.push(reading);
    child
        .service_field_reads
        .push(("power".into(), "percent".into()));
    let (parent, leaf) = (root.id, child.id);
    root.children.push(child);

    let deps = NodeServiceFieldDependencies::build(&root);
    assert_eq!(
        deps.nodes_reading_field("audio", "percent"),
        &HashSet::from([parent, leaf])
    );
    assert_eq!(
        deps.nodes_reading_field("power", "percent"),
        &HashSet::from([leaf])
    );
}

#[test]
fn node_service_field_deps_reverse_lookup() {
    let mut node = WidgetNode::new("text");
    node.service_field_reads
        .push(("audio".to_string(), "percent".to_string()));
    let id = node.id;
    let mut root = WidgetNode::new("column");
    root.children.push(node);

    let deps = NodeServiceFieldDependencies::build(&root);
    let nodes = deps.nodes_reading_field("audio", "percent");
    assert!(nodes.contains(&id));
}

#[test]
fn node_service_field_deps_unknown_field_empty() {
    let root = WidgetNode::new("column");
    let deps = NodeServiceFieldDependencies::build(&root);
    let result = deps.nodes_reading_field("bogus", "x");
    assert!(result.is_empty());
}
