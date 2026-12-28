//! `WorkflowGraph`, a fork extension that is not in any A2UI catalog: a tree of agent threads
//! drawn as boxes, one row per depth, with a line from each parent to its children.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, AnyElement, App, ClickEvent, ElementId, Global, Hsla, TextRun, Window,
    canvas, div, point, pulsating_between, px,
};
use serde_json::Value;
use ui::{TextSize, Tooltip, prelude::*};

use super::layout::invalid;
use super::report::{item_object, item_required, literal_text};
use crate::catalog::Catalog;
use crate::charts::paint::paint_polyline;
use crate::error::{ErrorCode, ProtocolError};
use crate::protocol::ComponentSpec;
use crate::render_context::RenderContext;

const NODE_WIDTH: f32 = 168.;
const MAX_NODE_WIDTH: f32 = 280.;
/// How far a node may shrink in a pane that cannot hold `NODE_WIDTH`, before the graph scrolls.
const MIN_NODE_WIDTH: f32 = 120.;
const WIDTH_STEP: f32 = 8.;
/// Room left of wrapped siblings for the line that reaches the lower rows.
const GUTTER: f32 = 12.;
const NODE_HEIGHT: f32 = 48.;
const COLUMN_GAP: f32 = 16.;
const ROW_GAP: f32 = 32.;
const LINE_WIDTH: f32 = 2.;
const ACTIVE_LINE_WIDTH: f32 = 4.;
const PULSE_DURATION: Duration = Duration::from_secs(4);

/// When each thread was last sent a message. Never holds what was sent.
#[derive(Default)]
struct MessagePulses(HashMap<String, Instant>);

impl Global for MessagePulses {}

/// Lights up the lines that lead to this thread's box, in every graph that has one.
pub fn message_sent(thread_id: &str, cx: &mut App) {
    let now = cx.background_executor().now();
    let pulses = &mut cx.default_global::<MessagePulses>().0;
    pulses.retain(|_, sent| now.duration_since(*sent) < PULSE_DURATION);
    pulses.insert(thread_id.to_string(), now);
    // Redraws without replacing any surface, so what was typed into a form stays.
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(PULSE_DURATION).await;
        cx.update(|cx| cx.refresh_windows());
    })
    .detach();
}

/// The nodes whose line from their parent is lit: each thread sent a message less than
/// `PULSE_DURATION` ago, and everything above it.
fn lit_nodes(
    nodes: &[WorkflowNode],
    edges: &[(usize, usize)],
    sent: &HashMap<String, Instant>,
    now: Instant,
) -> HashSet<usize> {
    let parents: HashMap<usize, usize> = edges
        .iter()
        .map(|&(parent, child)| (child, parent))
        .collect();
    let mut lit = HashSet::new();
    for (index, node) in nodes.iter().enumerate() {
        let is_recent = node
            .thread_id
            .as_ref()
            .and_then(|thread_id| sent.get(thread_id))
            .is_some_and(|&sent| now.duration_since(sent) < PULSE_DURATION);
        if !is_recent {
            continue;
        }
        let mut child = index;
        while let Some(&parent) = parents.get(&child) {
            lit.insert(child);
            child = parent;
        }
    }
    lit
}

pub fn register(catalog: &mut Catalog) {
    catalog.register("WorkflowGraph", render_workflow_graph);
}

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
    /// The thread this box stands for, so that a message sent to it lights the line.
    pub thread_id: Option<String>,
    /// Clicking the node sends this to the pane's action handler, when it has one.
    pub action: Option<Value>,
}

/// Reads `nodes`, a list of objects with `id`*, `label`*, `parentId`, `sublabel`, `status`,
/// `threadId` and `action`. Like every list prop, the whole list can be bound to the data model.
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
                thread_id: literal_text(object, "threadId"),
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

impl WorkflowStatus {
    fn color(self) -> Color {
        match self {
            Self::Running => Color::Info,
            Self::NeedsApproval => Color::Warning,
            Self::Done => Color::Success,
            Self::Failed => Color::Error,
            Self::Idle => Color::Muted,
        }
    }
}

/// Where everything goes, in pixels from the top left of the graph.
#[derive(Clone, Debug, Default, PartialEq)]
struct Arrangement {
    /// The top left of each node, in the order of the nodes.
    origins: Vec<(f32, f32)>,
    node_width: f32,
    /// The height of each node, in the order of the nodes.
    heights: Vec<f32>,
    /// The child of each line from a parent, and the line's points.
    lines: Vec<(usize, Vec<(f32, f32)>)>,
    width: f32,
    height: f32,
}

/// What decides how many lines each node's label takes.
struct Labels {
    /// The width of each label on one line.
    widths: Vec<f32>,
    /// What a node's width spends on things other than its label.
    chrome: f32,
    line_height: f32,
}

impl Labels {
    fn lines(&self, index: usize, node_width: f32) -> usize {
        let fits = self
            .widths
            .get(index)
            .is_none_or(|&width| width <= node_width - self.chrome);
        if fits { 1 } else { 2 }
    }

    /// One height for each depth, so that the boxes in a row match.
    fn heights(&self, layout: &WorkflowLayout, node_width: f32) -> Vec<f32> {
        let mut rows = vec![NODE_HEIGHT; layout.rows];
        for (index, position) in layout.positions.iter().enumerate() {
            if self.lines(index, node_width) > 1 {
                rows[position.depth] = NODE_HEIGHT + self.line_height;
            }
        }
        layout
            .positions
            .iter()
            .map(|position| rows[position.depth])
            .collect()
    }
}

/// Arranges the graph in `available` pixels, or unwrapped before the pane has been measured.
/// Nodes are as wide as they can be without making the graph taller.
fn arrange(layout: &WorkflowLayout, labels: &Labels, available: Option<f32>) -> Arrangement {
    let Some(available) = available else {
        return arrange_at(layout, labels, f32::INFINITY, NODE_WIDTH);
    };
    let mut narrowest = NODE_WIDTH.min(available).max(MIN_NODE_WIDTH);
    let mut shortest = arrange_at(layout, labels, available, narrowest);
    // The gutters take room too, so a very narrow pane needs narrower nodes still.
    while shortest.width > available && narrowest > MIN_NODE_WIDTH {
        narrowest = (narrowest - WIDTH_STEP).max(MIN_NODE_WIDTH);
        shortest = arrange_at(layout, labels, available, narrowest);
    }
    let mut width = MAX_NODE_WIDTH;
    while width > narrowest {
        let candidate = arrange_at(layout, labels, available, width);
        if candidate.height <= shortest.height && candidate.width <= available {
            return candidate;
        }
        width -= WIDTH_STEP;
    }
    shortest
}

fn arrange_at(
    layout: &WorkflowLayout,
    labels: &Labels,
    available: f32,
    node_width: f32,
) -> Arrangement {
    let count = layout.positions.len();
    let mut children = vec![Vec::new(); count];
    let mut is_child = vec![false; count];
    for &(parent, child) in &layout.edges {
        children[parent].push(child);
        is_child[child] = true;
    }
    let mut roots: Vec<usize> = (0..count).filter(|&index| !is_child[index]).collect();
    roots.sort_by(|&first, &second| {
        layout.positions[first]
            .column
            .total_cmp(&layout.positions[second].column)
    });
    let mut arranger = Arranger {
        children,
        node_width,
        arrangement: Arrangement {
            origins: vec![(0., 0.); count],
            node_width,
            heights: labels.heights(layout, node_width),
            ..Arrangement::default()
        },
    };
    arranger.place_row(&roots, 0., 0., available);
    arranger.arrangement
}

struct Arranger {
    children: Vec<Vec<usize>>,
    node_width: f32,
    arrangement: Arrangement,
}

impl Arranger {
    /// The width of a subtree that is not wrapped.
    fn natural_width(&self, index: usize) -> f32 {
        self.row_width(&self.children[index]).max(self.node_width)
    }

    fn row_width(&self, row: &[usize]) -> f32 {
        let widths: f32 = row.iter().map(|&index| self.natural_width(index)).sum();
        widths + COLUMN_GAP * row.len().saturating_sub(1) as f32
    }

    /// Places the subtrees of `siblings` left to right from `(left, top)`, starting a new row
    /// when the next one does not fit. Returns the size used and how many are in the first row.
    fn place_row(
        &mut self,
        siblings: &[usize],
        left: f32,
        top: f32,
        available: f32,
    ) -> (f32, f32, usize) {
        let (mut x, mut y, mut row_height, mut width) = (0.0_f32, top, 0.0_f32, 0.0_f32);
        let mut first_row = 0;
        for &index in siblings {
            let expected = self.natural_width(index).min(available);
            if x > 0. && x + expected > available {
                y += row_height + ROW_GAP;
                x = 0.;
                row_height = 0.;
            }
            let (subtree_width, subtree_height) = self.place_subtree(index, left + x, y, available);
            if y == top {
                first_row += 1;
            }
            width = width.max(x + subtree_width);
            x += subtree_width + COLUMN_GAP;
            row_height = row_height.max(subtree_height);
        }
        (width, y + row_height - top, first_row)
    }

    /// Places `index` and everything under it, and returns the size of the box they fill. No
    /// line leaves that box, and lines inside it run only through gaps and the gutter.
    fn place_subtree(&mut self, index: usize, left: f32, top: f32, available: f32) -> (f32, f32) {
        let node_width = self.node_width;
        let node_height = self.arrangement.heights[index];
        let children = self.children[index].clone();
        if children.is_empty() {
            self.arrangement.origins[index] = (left, top);
            self.arrangement.width = self.arrangement.width.max(left + node_width);
            self.arrangement.height = self.arrangement.height.max(top + node_height);
            return (node_width, node_height);
        }
        let wraps = self.row_width(&children) > available;
        let gutter = if wraps { GUTTER } else { 0. };
        let children_top = top + node_height + ROW_GAP;
        let (block_width, block_height, first_row) =
            self.place_row(&children, left + gutter, children_top, available - gutter);
        let centre_of = |child: Option<&usize>| {
            child
                .and_then(|&child| self.arrangement.origins.get(child))
                .map_or(left, |origin| origin.0 + node_width / 2.)
        };
        let parent_x = (centre_of(children.first())
            + centre_of(children.get(first_row.saturating_sub(1))))
            / 2.;
        self.arrangement.origins[index] = (parent_x - node_width / 2., top);
        let parent_bottom = top + node_height;
        let bus = parent_bottom + ROW_GAP / 2.;
        for &child in &children {
            let (child_left, child_top) = self.arrangement.origins[child];
            let child_x = child_left + node_width / 2.;
            let mut line = vec![(parent_x, parent_bottom), (parent_x, bus)];
            if child_top > children_top {
                let trunk = left + GUTTER / 2.;
                let lower_bus = child_top - ROW_GAP / 2.;
                line.extend([(trunk, bus), (trunk, lower_bus), (child_x, lower_bus)]);
            } else {
                line.push((child_x, bus));
            }
            line.push((child_x, child_top));
            self.arrangement.lines.push((child, line));
        }
        let width = (block_width + gutter).max(node_width);
        let height = node_height + ROW_GAP + block_height;
        self.arrangement.width = self.arrangement.width.max(left + width);
        self.arrangement.height = self.arrangement.height.max(top + height);
        (width, height)
    }
}

type NodeClickListener = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn node_element(
    graph_id: &str,
    node: WorkflowNode,
    (left, top): (f32, f32),
    (width, height): (f32, f32),
    label_lines: usize,
    on_click: Option<NodeClickListener>,
    cx: &App,
) -> AnyElement {
    let status_color = node.status.color().color(cx);
    let dot = div()
        .size(px(8.))
        .flex_none()
        .rounded_full()
        .bg(status_color);
    let dot = if node.status == WorkflowStatus::Running {
        dot.with_animation(
            ElementId::from(format!("{graph_id}/{}/pulse", node.id)),
            Animation::new(Duration::from_secs(2))
                .repeat()
                .with_easing(pulsating_between(0.4, 1.0)),
            |dot, delta| dot.opacity(delta),
        )
        .into_any_element()
    } else {
        dot.into_any_element()
    };
    let node_id = node.id.clone();
    div()
        .id(ElementId::from(format!("{graph_id}/{}", node.id)))
        .debug_selector(move || format!("a2ui-workflow-node-{node_id}"))
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(width))
        .h(px(height))
        .px_2()
        .flex()
        .flex_col()
        .justify_center()
        .rounded_md()
        .border_1()
        .border_color(status_color)
        .bg(cx.theme().colors().elevated_surface_background)
        .tooltip(Tooltip::text(node.status.name()))
        .when_some(on_click, |element, on_click| {
            element
                .cursor_pointer()
                .hover(|style| style.bg(cx.theme().colors().element_hover))
                .on_click(on_click)
        })
        .child(
            div().flex().items_center().gap_1().child(dot).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(node.label).line_clamp(label_lines)),
            ),
        )
        .when_some(node.sublabel, |element, sublabel| {
            element.child(
                Label::new(sublabel)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .truncate(),
            )
        })
        .into_any_element()
}

fn line_canvas(lines: Vec<Vec<(f32, f32)>>, width: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for line in &lines {
                let points: Vec<_> = line
                    .iter()
                    .map(|&(x, y)| point(bounds.origin.x + px(x), bounds.origin.y + px(y)))
                    .collect();
                paint_polyline(window, &points, px(width), color);
            }
        },
    )
    .absolute()
    .size_full()
}

/// Drawn over the ordinary lines, which keeps them visible at the bottom of the fade.
fn pulse_overlay(graph_id: &str, lines: Vec<Vec<(f32, f32)>>, cx: &App) -> AnyElement {
    let overlay = div()
        .debug_selector(|| "a2ui-workflow-pulse".to_string())
        .absolute()
        .size_full()
        .child(line_canvas(
            lines,
            ACTIVE_LINE_WIDTH,
            cx.theme().colors().text_accent,
        ));
    // An animation that is reduced away rests at the start of the fade, which is dim.
    if cx.reduce_motion() {
        return overlay.into_any_element();
    }
    overlay
        .with_animation(
            ElementId::from(format!("{graph_id}/message-pulse")),
            Animation::new(Duration::from_secs(2))
                .repeat()
                .with_easing(pulsating_between(0.4, 1.0)),
            |overlay, delta| overlay.opacity(delta),
        )
        .into_any_element()
}

fn label_metrics(nodes: &[WorkflowNode], window: &Window, cx: &App) -> Labels {
    let rem_size = window.rem_size();
    let font_size = TextSize::Default.rems(cx).to_pixels(rem_size);
    let font = theme::theme_settings(cx).ui_font(cx).clone();
    let widths = nodes
        .iter()
        .map(|node| {
            let text = node.label.replace('\n', " ");
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .layout_line(text, font_size, &[run], None);
            f32::from(line.width)
        })
        .collect();
    Labels {
        widths,
        // Padding and the gap after the dot, then the dot and the border.
        chrome: f32::from(rem_size) * 1.25 + 8. + 2.,
        line_height: (f32::from(font_size) * 1.618).round(),
    }
}

/// Rows of siblings wrap to fit the pane. It scrolls sideways only when the pane cannot hold
/// even one node.
pub fn render_workflow_graph(
    spec: &ComponentSpec,
    context: &mut RenderContext,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let surface_id = context.surface().id.clone();
    // The pane's width is only known once painted, so it is kept for the next render.
    let available = window.use_keyed_state(
        ElementId::from(format!("a2ui/{surface_id}/{}/width", spec.id)),
        cx,
        |_, _| None::<f32>,
    );
    let nodes = parse_workflow_graph_props(spec, context).unwrap_or_else(|error| {
        context.report(error);
        Vec::new()
    });
    let mut layout = layout_workflow(spec, &nodes);
    for warning in layout.warnings.drain(..) {
        context.report(warning);
    }
    let labels = label_metrics(&nodes, window, cx);
    let arrangement = arrange(&layout, &labels, *available.read(cx));
    let now = cx.background_executor().now();
    let lit = cx
        .try_global::<MessagePulses>()
        .map_or_else(HashSet::new, |pulses| {
            lit_nodes(&nodes, &layout.edges, &pulses.0, now)
        });
    let lit_lines: Vec<_> = arrangement
        .lines
        .iter()
        .filter(|(child, _)| lit.contains(child))
        .map(|(_, line)| line.clone())
        .collect();
    let lines = arrangement
        .lines
        .into_iter()
        .map(|(_, line)| line)
        .collect();
    // The border colour is under 2:1 against the page; muted text is over 6:1.
    let edges = line_canvas(lines, LINE_WIDTH, cx.theme().colors().text_muted);
    let graph_id = spec.id.clone();
    let pulse = (!lit_lines.is_empty()).then(|| pulse_overlay(&graph_id, lit_lines, cx));
    let node_elements: Vec<AnyElement> = nodes
        .into_iter()
        .enumerate()
        .zip(arrangement.origins.into_iter().zip(arrangement.heights))
        .map(|((index, node), (origin, height))| {
            let on_click = node
                .action
                .as_ref()
                .and_then(|action| context.action_listener(spec, action))
                .map(|listener| Box::new(listener) as NodeClickListener);
            node_element(
                &graph_id,
                node,
                origin,
                (arrangement.node_width, height),
                labels.lines(index, arrangement.node_width),
                on_click,
                cx,
            )
        })
        .collect();
    let measure = canvas(
        move |bounds, window, cx| {
            let width = f32::from(bounds.size.width);
            if *available.read(cx) != Some(width) {
                window.defer(cx, move |_, cx| {
                    available.update(cx, |available, cx| {
                        *available = Some(width);
                        cx.notify();
                    })
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full();
    // Everything in the graph is positioned absolutely, so its contents never change the
    // measured width.
    div()
        .relative()
        .w_full()
        .min_w_0()
        .child(measure)
        .child(
            div()
                .id(ElementId::from(format!("{graph_id}/scroll")))
                .w_full()
                .overflow_x_scroll()
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w(px(MIN_NODE_WIDTH.min(arrangement.width)))
                        .h(px(arrangement.height))
                        .child(edges)
                        .children(pulse)
                        .children(node_elements),
                ),
        )
        .into_any_element()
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
        let action = json!({"name": "open_thread", "context": {"thread_id": "t1"}});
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

    /// A root with seven children, the second of which has three of its own.
    fn wide_layout() -> WorkflowLayout {
        let mut nodes = vec![json!({"id": "root", "label": "Root"})];
        for child in 0..7 {
            nodes.push(json!({"id": format!("c{child}"), "parentId": "root", "label": "Child"}));
        }
        for grandchild in 0..3 {
            nodes.push(json!({"id": format!("g{grandchild}"), "parentId": "c1", "label": "G"}));
        }
        layout_of(Value::Array(nodes)).1
    }

    fn short_labels() -> Labels {
        Labels {
            widths: Vec::new(),
            chrome: 30.,
            line_height: 20.,
        }
    }

    fn assert_nothing_overlaps(arrangement: &Arrangement) {
        let width = arrangement.node_width;
        for (index, &(left, top)) in arrangement.origins.iter().enumerate() {
            for &(other_left, other_top) in &arrangement.origins[index + 1..] {
                assert!(
                    left + width <= other_left
                        || other_left + width <= left
                        || top + arrangement.heights[index] <= other_top
                        || other_top + arrangement.heights[index] <= top
                );
            }
            for (_, line) in &arrangement.lines {
                for segment in line.windows(2) {
                    let (start, end) = (segment[0], segment[1]);
                    let crosses = start.0.min(end.0) < left + width
                        && start.0.max(end.0) > left
                        && start.1.min(end.1) < top + arrangement.heights[index]
                        && start.1.max(end.1) > top;
                    assert!(!crosses, "{segment:?} crosses the node at {left},{top}");
                }
            }
        }
    }

    #[test]
    fn scenario_siblings_that_do_not_fit_wrap_onto_more_rows() {
        let layout = wide_layout();
        for available in [1600., 900., 600., 400., 200., 150.] {
            let arrangement = arrange(&layout, &short_labels(), Some(available));
            assert!(arrangement.width <= available, "{available}");
            assert_eq!(arrangement.lines.len(), layout.edges.len());
            assert_nothing_overlaps(&arrangement);
        }
        let narrow = arrange(&layout, &short_labels(), Some(600.));
        let mut rows: Vec<f32> = narrow.origins[1..8].iter().map(|origin| origin.1).collect();
        rows.dedup();
        assert!(rows.len() > 1, "{rows:?}");
    }

    #[test]
    fn scenario_nodes_widen_when_there_is_room() {
        let (_, layout) = layout_of(json!([
            {"id": "root", "label": "Root"},
            {"id": "a", "parentId": "root", "label": "A"},
            {"id": "b", "parentId": "root", "label": "B"},
        ]));
        assert_eq!(
            arrange(&layout, &short_labels(), Some(2000.)).node_width,
            MAX_NODE_WIDTH
        );
        let snug = arrange(&layout, &short_labels(), Some(420.));
        assert!(snug.node_width > NODE_WIDTH && snug.node_width <= 202.);
        assert!(snug.width <= 420.);
        // Narrower than one node: the graph keeps a readable width and scrolls.
        assert_eq!(
            arrange(&layout, &short_labels(), Some(80.)).node_width,
            MIN_NODE_WIDTH
        );
    }

    #[gpui::test]
    fn scenario_resizing_the_pane_lays_the_graph_out_again(cx: &mut gpui::TestAppContext) {
        use crate::render_context::test_view::TestView;
        use crate::surface::ROOT_COMPONENT_ID;

        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
        let mut surface = Surface::new("workflow");
        surface.upsert_component(
            ComponentSpec::from_value(json!({
                "id": ROOT_COMPONENT_ID,
                "component": "WorkflowGraph",
                "nodes": [
                    {"id": "root", "label": "Root"},
                    {"id": "a", "parentId": "root", "label": "A"},
                    {"id": "b", "parentId": "root", "label": "B"},
                ]
            }))
            .expect("valid component"),
        );
        let (_, cx) = cx.add_window_view(|_, _| TestView {
            surface,
            catalog: Catalog::with_all_components(),
            roots: vec![ROOT_COMPONENT_ID.to_string()],
            errors: Vec::new(),
            rendered: false,
            width: None,
            action_handler: None,
        });
        for (window_width, one_row) in [(900., true), (250., false), (900., true)] {
            cx.simulate_resize(gpui::size(px(window_width), px(600.)));
            cx.run_until_parked();
            let first = cx.debug_bounds("a2ui-workflow-node-a").expect("laid out");
            let second = cx.debug_bounds("a2ui-workflow-node-b").expect("laid out");
            assert_eq!(first.top() == second.top(), one_row, "{window_width}");
            assert!(second.right() <= px(window_width));
        }
    }

    #[test]
    fn scenario_a_long_label_takes_a_second_line_and_grows_its_row() {
        let (_, layout) = layout_of(json!([
            {"id": "root", "label": "Root"},
            {"id": "long", "parentId": "root", "label": "Long"},
            {"id": "short", "parentId": "root", "label": "Short"},
            {"id": "below", "parentId": "long", "label": "Below"},
        ]));
        let labels = Labels {
            widths: vec![30., 400., 30., 30.],
            ..short_labels()
        };
        assert_eq!(labels.lines(1, MAX_NODE_WIDTH), 2);
        assert_eq!(labels.lines(2, MAX_NODE_WIDTH), 1);
        let arrangement = arrange(&layout, &labels, Some(900.));
        let tall = NODE_HEIGHT + 20.;
        assert_eq!(
            arrangement.heights,
            vec![NODE_HEIGHT, tall, tall, NODE_HEIGHT]
        );
        assert_eq!(arrangement.origins[3].1, NODE_HEIGHT + tall + ROW_GAP * 2.);
        assert_nothing_overlaps(&arrangement);
    }

    fn lit_after(sent: &[(&str, u64)], now: u64) -> Vec<usize> {
        let (nodes, layout) = layout_of(json!([
            {"id": "root", "label": "Root", "threadId": "r"},
            {"id": "a", "parentId": "root", "label": "A"},
            {"id": "b", "parentId": "a", "label": "B", "threadId": "tb"},
            {"id": "c", "parentId": "root", "label": "C", "threadId": "tc"},
        ]));
        let start = Instant::now();
        let sent = sent
            .iter()
            .map(|&(id, at)| (id.to_string(), start + Duration::from_secs(at)))
            .collect();
        let mut lit: Vec<usize> = lit_nodes(
            &nodes,
            &layout.edges,
            &sent,
            start + Duration::from_secs(now),
        )
        .into_iter()
        .collect();
        lit.sort();
        lit
    }

    #[test]
    fn scenario_a_message_lights_every_line_down_to_its_thread() {
        assert_eq!(lit_after(&[("tb", 0)], 1), vec![1, 2]);
        assert_eq!(lit_after(&[("r", 0)], 1), Vec::<usize>::new());
        assert_eq!(lit_after(&[("unknown", 0)], 1), Vec::<usize>::new());
    }

    #[test]
    fn scenario_a_lit_line_goes_dark_after_four_seconds() {
        assert_eq!(lit_after(&[("tc", 0)], 3), vec![3]);
        assert_eq!(lit_after(&[("tc", 0)], 4), Vec::<usize>::new());
    }

    #[test]
    fn scenario_messages_close_together_light_both_lines() {
        assert_eq!(lit_after(&[("tb", 0), ("tc", 2)], 3), vec![1, 2, 3]);
        assert_eq!(lit_after(&[("tb", 0), ("tc", 2)], 5), vec![3]);
    }

    #[gpui::test]
    fn scenario_a_second_message_keeps_the_line_lit(cx: &mut gpui::TestAppContext) {
        use crate::render_context::test_view::TestView;
        use crate::surface::ROOT_COMPONENT_ID;

        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
        let mut surface = Surface::new("workflow");
        surface.upsert_component(
            ComponentSpec::from_value(json!({
                "id": ROOT_COMPONENT_ID,
                "component": "WorkflowGraph",
                "nodes": [
                    {"id": "root", "label": "Root"},
                    {"id": "a", "parentId": "root", "label": "A", "threadId": "t"},
                ]
            }))
            .expect("valid component"),
        );
        let (_, cx) = cx.add_window_view(|_, _| TestView {
            surface,
            catalog: Catalog::with_all_components(),
            roots: vec![ROOT_COMPONENT_ID.to_string()],
            errors: Vec::new(),
            rendered: false,
            width: None,
            action_handler: None,
        });
        cx.run_until_parked();
        for reduce_motion in [false, true] {
            cx.update(|_, cx| cx.set_reduce_motion(reduce_motion));
            assert!(cx.debug_bounds("a2ui-workflow-pulse").is_none());
            for _ in 0..2 {
                cx.update(|_, cx| message_sent("t", cx));
                cx.executor().advance_clock(Duration::from_secs(3));
                cx.run_until_parked();
                assert!(cx.debug_bounds("a2ui-workflow-pulse").is_some());
            }
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            assert!(cx.debug_bounds("a2ui-workflow-pulse").is_none());
        }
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

    #[gpui::test]
    fn scenario_the_workflow_fixture_renders_children_below_their_parent(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::render_context::test_view::{render_at_width, render_in_view};
        use crate::surface::{ROOT_COMPONENT_ID, SurfaceStore};

        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
        let mut store = SurfaceStore::default();
        assert!(
            store
                .apply_jsonl(include_str!("../../fixtures/workflow.a2ui.jsonl"))
                .is_empty()
        );
        let surface = store
            .surface("workflow")
            .expect("the fixture creates its surface")
            .clone();
        let errors = render_in_view(
            cx,
            surface.clone(),
            Catalog::with_all_components(),
            &[ROOT_COMPONENT_ID],
        );
        assert_eq!(errors, Vec::new());

        let cx = render_at_width(
            cx,
            surface,
            Catalog::with_all_components(),
            ROOT_COMPONENT_ID,
            300.,
        );
        let bounds = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
            cx.debug_bounds(selector).expect("the node was laid out")
        };
        let root = bounds(cx, "a2ui-workflow-node-root");
        let edit = bounds(cx, "a2ui-workflow-node-edit");
        let tests = bounds(cx, "a2ui-workflow-node-tests");
        assert!(edit.top() >= root.bottom());
        assert!(tests.top() >= edit.bottom());
        assert_eq!(edit.left(), tests.left());
    }

    #[gpui::test]
    fn scenario_clicking_a_node_sends_its_action_to_the_handler(cx: &mut gpui::TestAppContext) {
        use crate::render_context::{ActionEvent, ActionHandler, test_view::TestView};
        use crate::surface::ROOT_COMPONENT_ID;
        use gpui::Modifiers;
        use std::{cell::RefCell, rc::Rc};

        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
        let mut surface = Surface::new("workflow");
        surface.upsert_component(
            ComponentSpec::from_value(json!({
                "id": ROOT_COMPONENT_ID,
                "component": "WorkflowGraph",
                "nodes": [{
                    "id": "a",
                    "label": "A",
                    "action": {"name": "open_thread", "context": {"thread_id": "t1"}}
                }]
            }))
            .expect("valid component"),
        );
        let events = Rc::new(RefCell::new(Vec::new()));
        let handler: ActionHandler = Rc::new({
            let events = events.clone();
            move |event: &ActionEvent, _: &mut Window, _: &mut App| {
                events.borrow_mut().push(event.clone())
            }
        });
        let (_, cx) = cx.add_window_view(|_, _| TestView {
            surface,
            catalog: Catalog::with_all_components(),
            roots: vec![ROOT_COMPONENT_ID.to_string()],
            errors: Vec::new(),
            rendered: false,
            width: None,
            action_handler: Some(handler),
        });
        cx.run_until_parked();
        let node = cx
            .debug_bounds("a2ui-workflow-node-a")
            .expect("the node was laid out");
        cx.simulate_click(node.center(), Modifiers::none());

        let events = events.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].name, "open_thread");
        assert_eq!(events[0].context.get("thread_id"), Some(&json!("t1")));
    }
}
