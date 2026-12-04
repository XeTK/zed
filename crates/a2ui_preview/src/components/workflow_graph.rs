//! `WorkflowGraph`, a fork extension that is not in any A2UI catalog: a tree of agent threads
//! drawn as boxes, one row per depth, with a line from each parent to its children.

use std::collections::HashMap;

use serde_json::Value;

use super::layout::invalid;
use super::report::{item_object, item_required, literal_text};
use crate::error::{ErrorCode, ProtocolError};
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkflowStatus {
    Running,
    NeedsApproval,
    Done,
    Failed,
    #[default]
    Idle,
}

impl WorkflowStatus {
    /// An unknown word is idle rather than an error, so a newer status from a newer Zed still
    /// renders.
    pub fn from_name(name: &str) -> Self {
        match name {
            "running" => Self::Running,
            "needs_approval" => Self::NeedsApproval,
            "done" => Self::Done,
            "failed" => Self::Failed,
            _ => Self::Idle,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::NeedsApproval => "needs_approval",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Idle => "idle",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkflowNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub label: String,
    pub sublabel: Option<String>,
    pub status: WorkflowStatus,
    /// Kept as written for the pane's action handler; the graph itself does not act on it.
    pub action: Option<Value>,
}

/// Reads `nodes`, a list of objects with `id`*, `label`*, `parentId`, `sublabel`, `status` and
/// `action`. Like every list prop, the whole list can be bound to the data model.
pub fn parse_workflow_graph_props(
    spec: &ComponentSpec,
    context: &mut RenderContext,
) -> Result<Vec<WorkflowNode>, ProtocolError> {
    let items = context
        .list(spec, "nodes")
        .ok_or_else(|| invalid(spec, "nodes", "is required".to_string()))?;
    let mut seen = HashMap::new();
    items
        .iter()
        .enumerate()
        .map(|(index, item)| -> Result<WorkflowNode, ProtocolError> {
            let object = item_object(spec, "nodes", item)?;
            let id = item_required(spec, "nodes", object, "id")?;
            if seen.insert(id.clone(), index).is_some() {
                return Err(invalid(
                    spec,
                    "nodes",
                    format!("node id {id:?} is used twice"),
                ));
            }
            Ok(WorkflowNode {
                parent_id: literal_text(object, "parentId"),
                label: item_required(spec, "nodes", object, "label")?,
                sublabel: literal_text(object, "sublabel"),
                status: literal_text(object, "status")
                    .map(|status| WorkflowStatus::from_name(&status))
                    .unwrap_or_default(),
                action: object
                    .get("action")
                    .filter(|action| !action.is_null())
                    .cloned(),
                id,
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NodePosition {
    pub depth: usize,
    /// In node widths from the left edge. A parent sits halfway between its first and last
    /// child, so it can be a half.
    pub column: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkflowLayout {
    /// One per node, in the order of the nodes.
    pub positions: Vec<NodePosition>,
    /// `(parent, child)` node indices.
    pub edges: Vec<(usize, usize)>,
    pub columns: usize,
    pub rows: usize,
    pub warnings: Vec<ProtocolError>,
}

/// Leaves take the next free column in the order they are given, and each parent is centred
/// over its children. A node whose parent is missing, or that sits in a parent cycle, becomes a
/// root and gets a warning.
pub fn layout_workflow(spec: &ComponentSpec, nodes: &[WorkflowNode]) -> WorkflowLayout {
    let index_of: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (node.id.as_str(), index))
        .collect();
    let mut layout = WorkflowLayout {
        positions: vec![NodePosition::default(); nodes.len()],
        ..WorkflowLayout::default()
    };
    let mut children = vec![Vec::new(); nodes.len()];
    let mut roots = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        match node.parent_id.as_deref() {
            None => roots.push(index),
            Some(parent_id) => match index_of.get(parent_id) {
                Some(&parent) if parent != index => children[parent].push(index),
                _ => {
                    layout.warnings.push(warning(
                        spec,
                        format!(
                            "node {:?} has no parent {parent_id:?}, so it is drawn as a root",
                            node.id
                        ),
                    ));
                    roots.push(index);
                }
            },
        }
    }

    let mut placed = vec![false; nodes.len()];
    let mut next_column = 0.0;
    for root in roots {
        place(
            root,
            0,
            &children,
            &mut placed,
            &mut next_column,
            &mut layout,
        );
    }
    for index in 0..nodes.len() {
        if !placed[index] {
            layout.warnings.push(warning(
                spec,
                format!(
                    "node {:?} is in a parent cycle, so it is drawn as a root",
                    nodes[index].id
                ),
            ));
            place(
                index,
                0,
                &children,
                &mut placed,
                &mut next_column,
                &mut layout,
            );
        }
    }
    layout.columns = next_column as usize;
    layout
}

fn place(
    index: usize,
    depth: usize,
    children: &[Vec<usize>],
    placed: &mut [bool],
    next_column: &mut f32,
    layout: &mut WorkflowLayout,
) -> f32 {
    placed[index] = true;
    layout.rows = layout.rows.max(depth + 1);
    let mut child_columns = Vec::new();
    for &child in &children[index] {
        if !placed[child] {
            layout.edges.push((index, child));
            child_columns.push(place(
                child,
                depth + 1,
                children,
                placed,
                next_column,
                layout,
            ));
        }
    }
    let column = match (child_columns.first(), child_columns.last()) {
        (Some(first), Some(last)) => (first + last) / 2.0,
        _ => {
            let column = *next_column;
            *next_column += 1.0;
            column
        }
    };
    layout.positions[index] = NodePosition { depth, column };
    column
}

fn warning(spec: &ComponentSpec, message: String) -> ProtocolError {
    ProtocolError::new(
        ErrorCode::IntegrityError,
        format!("{} {:?}: {message}", spec.component, spec.id),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::catalog::Catalog;
    use crate::data_model::DataModel;
    use crate::surface::Surface;

    fn spec(nodes: Value) -> ComponentSpec {
        ComponentSpec::from_value(
            json!({"id": "graph", "component": "WorkflowGraph", "nodes": nodes}),
        )
        .expect("valid component")
    }

    fn parse(
        nodes: Value,
        model: Value,
    ) -> (Result<Vec<WorkflowNode>, ProtocolError>, Vec<ProtocolError>) {
        let mut surface = Surface::new("test");
        surface.data_model = DataModel::new(model);
        let spec = spec(nodes);
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse_workflow_graph_props(&spec, &mut context);
        (result, context.take_errors())
    }

    fn layout_of(nodes: Value) -> (Vec<WorkflowNode>, WorkflowLayout) {
        let (result, errors) = parse(nodes.clone(), json!({}));
        assert!(errors.is_empty());
        let nodes_parsed = result.expect("valid nodes");
        let layout = layout_workflow(&spec(nodes), &nodes_parsed);
        (nodes_parsed, layout)
    }

    fn message_of<T>(result: &Result<T, ProtocolError>) -> String {
        result
            .as_ref()
            .err()
            .map(|error| error.message.clone())
            .unwrap_or_default()
    }

    #[test]
    fn scenario_a_workflow_graph_places_each_thread_one_row_below_its_parent() {
        let (_, layout) = layout_of(json!([
            {"id": "root", "label": "Root"},
            {"id": "child", "parentId": "root", "label": "Child"},
            {"id": "grandchild", "parentId": "child", "label": "Grandchild"},
        ]));
        let depths: Vec<usize> = layout
            .positions
            .iter()
            .map(|position| position.depth)
            .collect();
        assert_eq!(depths, vec![0, 1, 2]);
        assert_eq!(layout.rows, 3);
        assert_eq!(layout.edges, vec![(0, 1), (1, 2)]);
        assert!(layout.warnings.is_empty());
    }

    #[test]
    fn scenario_sibling_threads_keep_the_order_they_are_given() {
        let (_, layout) = layout_of(json!([
            {"id": "root", "label": "Root"},
            {"id": "b", "parentId": "root", "label": "B"},
            {"id": "a", "parentId": "root", "label": "A"},
            {"id": "c", "parentId": "root", "label": "C"},
        ]));
        let columns: Vec<f32> = layout.positions[1..]
            .iter()
            .map(|position| position.column)
            .collect();
        assert_eq!(columns, vec![0.0, 1.0, 2.0]);
        assert_eq!(layout.columns, 3);
    }

    #[test]
    fn scenario_a_parent_is_centred_over_its_children() {
        let (_, layout) = layout_of(json!([
            {"id": "root", "label": "Root"},
            {"id": "left", "parentId": "root", "label": "Left"},
            {"id": "right", "parentId": "root", "label": "Right"},
            {"id": "second-root", "label": "Second root"},
        ]));
        assert_eq!(layout.positions[0].column, 0.5);
        assert_eq!(
            layout.positions[3],
            NodePosition {
                depth: 0,
                column: 2.0
            }
        );
    }

    #[test]
    fn scenario_a_node_whose_parent_is_missing_is_drawn_as_a_root_with_a_warning() {
        let (_, layout) = layout_of(json!([
            {"id": "root", "label": "Root"},
            {"id": "orphan", "parentId": "gone", "label": "Orphan"},
            {"id": "own-parent", "parentId": "own-parent", "label": "Own parent"},
        ]));
        assert!(layout.positions.iter().all(|position| position.depth == 0));
        assert_eq!(layout.warnings.len(), 2);
        assert!(
            layout.warnings[0]
                .message
                .contains("\"orphan\" has no parent \"gone\"")
        );
    }

    #[test]
    fn scenario_a_parent_cycle_is_broken_with_a_warning_instead_of_hanging() {
        let (_, layout) = layout_of(json!([
            {"id": "a", "parentId": "b", "label": "A"},
            {"id": "b", "parentId": "a", "label": "B"},
        ]));
        assert_eq!(layout.positions[0].depth, 0);
        assert_eq!(layout.positions[1].depth, 1);
        assert_eq!(layout.edges, vec![(0, 1)]);
        assert_eq!(layout.warnings.len(), 1);
        assert!(layout.warnings[0].message.contains("parent cycle"));
    }

    #[test]
    fn scenario_unknown_statuses_look_idle() {
        let (result, _) = parse(
            json!([
                {"id": "a", "label": "A", "status": "running"},
                {"id": "b", "label": "B", "status": "needs_approval"},
                {"id": "c", "label": "C", "status": "done"},
                {"id": "d", "label": "D", "status": "failed"},
                {"id": "e", "label": "E", "status": "paused"},
                {"id": "f", "label": "F"},
            ]),
            json!({}),
        );
        let statuses: Vec<WorkflowStatus> = result
            .expect("valid nodes")
            .iter()
            .map(|node| node.status)
            .collect();
        assert_eq!(
            statuses,
            vec![
                WorkflowStatus::Running,
                WorkflowStatus::NeedsApproval,
                WorkflowStatus::Done,
                WorkflowStatus::Failed,
                WorkflowStatus::Idle,
                WorkflowStatus::Idle,
            ]
        );
    }

    #[test]
    fn scenario_a_node_keeps_its_action_for_the_pane_to_handle() {
        let action = json!({"event": {"name": "open_thread", "context": {"thread_id": "t1"}}});
        let (result, errors) = parse(
            json!([{"id": "a", "label": "A", "sublabel": "Zed Agent", "action": action}]),
            json!({}),
        );
        assert!(errors.is_empty());
        assert_eq!(
            result,
            Ok(vec![WorkflowNode {
                id: "a".to_string(),
                label: "A".to_string(),
                sublabel: Some("Zed Agent".to_string()),
                action: Some(action),
                ..WorkflowNode::default()
            }])
        );
    }

    #[test]
    fn scenario_workflow_nodes_can_be_bound_to_the_data_model() {
        let (result, errors) = parse(
            json!({"@path": "/workflow/nodes"}),
            json!({"workflow": {"nodes": [{"id": "a", "label": "Bound"}]}}),
        );
        assert!(errors.is_empty());
        assert_eq!(result.expect("valid nodes")[0].label, "Bound");
    }

    #[test]
    fn invalid_nodes_are_errors() {
        let (result, _) = parse(json!([{"label": "No id"}]), json!({}));
        assert!(message_of(&result).contains("items need `id`"));
        let (result, _) = parse(json!([{"id": "a"}]), json!({}));
        assert!(message_of(&result).contains("items need `label`"));
        let (result, _) = parse(json!(["a"]), json!({}));
        assert!(message_of(&result).contains("every item must be an object"));
        let (result, _) = parse(
            json!([{"id": "a", "label": "A"}, {"id": "a", "label": "Again"}]),
            json!({}),
        );
        assert!(message_of(&result).contains("node id \"a\" is used twice"));
        let spec = ComponentSpec::from_value(json!({"id": "graph", "component": "WorkflowGraph"}))
            .expect("valid component");
        let surface = Surface::new("test");
        let catalog = Catalog::new();
        let mut context = RenderContext::new(&surface, &catalog);
        let result = parse_workflow_graph_props(&spec, &mut context);
        assert!(message_of(&result).contains("prop `nodes`: is required"));
    }
}
