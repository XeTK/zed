//! "Show Workflow Graph" (the workflow the active thread belongs to) and
//! "Show Agents Overview" (every recent workflow, by project), drawn in the
//! A2UI preview pane and kept up to date while the tab is open.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use a2ui_preview::preview_view::A2uiPreviewView;
use a2ui_preview::{ActionEvent, ActionHandler};
use anyhow::{Context as _, Result, ensure};
use gpui::{App, Context, Entity, Global, WeakEntity, Window, WindowHandle};
use language::Buffer;
use serde_json::{Value, json};
use util::ResultExt as _;
use workspace::{MultiWorkspace, Workspace};

use crate::thread_metadata_store::{ThreadId, ThreadMetadataStore};
use crate::{
    Agent, AgentPanel, AgentThreadSource, ConversationView, ShowAgentsOverview, ShowWorkflowGraph,
};

const SURFACE_ID: &str = "workflow";
const OVERVIEW_HOURS: i64 = 24;
// shortcut: polls instead of observing every thread in the tree; switch to
// subscriptions if a second is too slow or the trees get large.
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

struct OpenWorkflowGraph {
    view: WeakEntity<A2uiPreviewView>,
    buffer: WeakEntity<Buffer>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GraphKey {
    /// The workflow under this root thread.
    Workflow(ThreadId),
    Overview,
}

#[derive(Default)]
struct OpenWorkflowGraphs(HashMap<GraphKey, OpenWorkflowGraph>);
impl Global for OpenWorkflowGraphs {}

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace
            .register_action(|workspace, _: &ShowWorkflowGraph, window, cx| {
                show_workflow_graph(workspace, window, cx).log_err();
            })
            .register_action(|workspace, _: &ShowAgentsOverview, window, cx| {
                show_graph(GraphKey::Overview, workspace, window, cx);
            });
    })
    .detach();
}

pub(crate) fn show_workflow_graph(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Result<()> {
    let panel = workspace
        .panel::<AgentPanel>(cx)
        .context("the agent panel is not loaded")?;
    let thread_id = panel
        .read(cx)
        .active_thread_id(cx)
        .context("no thread is open in the agent panel")?;
    let root = crate::thread_control::workflow_root(thread_id, &|_| true, cx);
    show_graph(GraphKey::Workflow(root), workspace, window, cx);
    Ok(())
}

/// Brings back the graph's tab if it is open, or opens it.
pub(crate) fn show_graph(
    key: GraphKey,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let text = graph_text(key, cx);
    let existing = cx
        .try_global::<OpenWorkflowGraphs>()
        .and_then(|open| open.0.get(&key))
        .and_then(|graph| Some((graph.view.upgrade()?, graph.buffer.upgrade()?)));
    if let Some((view, buffer)) = existing
        && workspace.activate_item(&view, true, true, window, cx)
    {
        set_text_if_changed(&buffer, text, cx);
        return;
    }

    let buffer = workspace.project().update(cx, |project, cx| {
        project.create_local_buffer(&text, None, false, cx)
    });
    let view = A2uiPreviewView::new(buffer.clone(), cx);
    let handler = open_thread_handler();
    view.update(cx, |view, cx| view.set_action_handler(Some(handler), cx));
    cx.default_global::<OpenWorkflowGraphs>().0.insert(
        key,
        OpenWorkflowGraph {
            view: view.downgrade(),
            buffer: buffer.downgrade(),
        },
    );
    workspace.add_item_to_active_pane(Box::new(view.clone()), None, true, window, cx);

    let view = view.downgrade();
    cx.spawn(async move |_, cx| {
        loop {
            cx.background_executor().timer(REFRESH_INTERVAL).await;
            if view.upgrade().is_none() {
                break;
            }
            cx.update(|cx| {
                let text = graph_text(key, cx);
                set_text_if_changed(&buffer, text, cx);
            });
        }
    })
    .detach();
}

#[cfg(test)]
pub(crate) fn open_graph_text(key: GraphKey, cx: &App) -> Option<String> {
    let buffer = cx
        .global::<OpenWorkflowGraphs>()
        .0
        .get(&key)?
        .buffer
        .upgrade()?;
    Some(buffer.read(cx).text())
}

fn set_text_if_changed(buffer: &Entity<Buffer>, text: String, cx: &mut App) {
    buffer.update(cx, |buffer, cx| {
        if buffer.text() != text {
            buffer.set_text(text, cx);
        }
    });
}

fn graph_text(key: GraphKey, cx: &App) -> String {
    match key {
        GraphKey::Workflow(root) => {
            let mut workflow = crate::thread_control::workflow(root, &|_| true, cx);
            let nodes = match workflow["nodes"].take() {
                Value::Array(nodes) => nodes,
                _ => Vec::new(),
            };
            surface_jsonl("Workflow", vec![(None, nodes)])
        }
        GraphKey::Overview => {
            let since = chrono::Utc::now() - chrono::Duration::hours(OVERVIEW_HOURS);
            let projects = crate::thread_control::recent_workflows(since, &|_| true, cx);
            surface_jsonl(
                "Agents",
                projects
                    .into_iter()
                    .map(|(project, nodes)| (Some(project), nodes))
                    .collect(),
            )
        }
    }
}

/// The A2UI surface for `get_workflow` nodes: a title, then for each section
/// an optional heading and a `WorkflowGraph` whose nodes open their thread
/// when clicked.
fn surface_jsonl(title: &str, sections: Vec<(Option<String>, Vec<Value>)>) -> String {
    let mut children = vec![json!("title")];
    let mut components = vec![json!({ "id": "title", "component": "Title", "text": title })];
    let mut data = Vec::new();
    for (index, (heading, nodes)) in sections.into_iter().enumerate() {
        if let Some(heading) = heading {
            let id = format!("heading-{index}");
            components.push(json!({ "id": id, "component": "Heading", "text": heading }));
            children.push(json!(id));
        }
        let id = format!("graph-{index}");
        components.push(json!({
            "id": id,
            "component": "WorkflowGraph",
            "nodes": { "@path": format!("/sections/{index}/nodes") },
        }));
        children.push(json!(id));
        let nodes: Vec<Value> = nodes.iter().map(graph_node).collect();
        data.push(json!({ "nodes": nodes }));
    }
    if data.is_empty() {
        components.push(json!({
            "id": "empty",
            "component": "Text",
            "text": format!("No agent threads in the last {OVERVIEW_HOURS} hours."),
        }));
        children.push(json!("empty"));
    }
    components.insert(
        0,
        json!({ "id": "root", "component": "Column", "children": children }),
    );
    let create = json!({
        "version": "1.0",
        "createSurface": {
            "surfaceId": SURFACE_ID,
            "dataModel": { "sections": data },
            "components": components,
        },
    });
    format!("{create}\n")
}

fn graph_node(node: &Value) -> Value {
    let is_subagent = node["kind"] == "subagent";
    // A subagent has no thread of its own to open, so it opens its parent.
    let thread_to_open = if is_subagent {
        &node["parent_thread_id"]
    } else {
        &node["id"]
    };
    json!({
        "id": node["id"],
        "parentId": node["parent_thread_id"],
        "label": node["title"],
        "sublabel": sublabel(node, is_subagent),
        "status": graph_status(node["status"].as_str().unwrap_or_default()),
        "action": { "name": "open_thread", "context": { "thread_id": thread_to_open } },
    })
}

/// "Zed Agent · Claude Opus 5.5", or just the agent when the model is unknown
/// (a saved thread, or an agent that picks its own model).
fn sublabel(node: &Value, is_subagent: bool) -> String {
    let agent = if is_subagent {
        "subagent"
    } else {
        match node["agent"].as_str().unwrap_or_default() {
            id if id == agent::ZED_AGENT_ID.as_ref() => "Zed Agent",
            id => id,
        }
    };
    match node["model"].as_str() {
        Some(model) => format!("{agent} · {model}"),
        None => agent.to_string(),
    }
}

fn graph_status(status: &str) -> &'static str {
    match status {
        "running" => "running",
        "waiting_for_confirmation" => "needs_approval",
        "done" => "done",
        "failed" => "failed",
        _ => "idle",
    }
}

fn open_thread_handler() -> ActionHandler {
    Rc::new(|event: &ActionEvent, window: &mut Window, cx: &mut App| {
        if event.name != "open_thread" {
            return;
        }
        let Some(thread_key) = event.context.get("thread_id").and_then(Value::as_str) else {
            return;
        };
        let thread_id = ThreadMetadataStore::global(cx)
            .read(cx)
            .entries()
            .map(|metadata| metadata.thread_id)
            .find(|thread_id| thread_id.to_key_string() == thread_key);
        match thread_id {
            Some(thread_id) => open_thread(thread_id, window, cx),
            None => log::error!("no thread with id {thread_key}"),
        }
    })
}

/// Opens the thread where it already is, in any window, as a tab or in an agent panel. Otherwise
/// loads it in the workspace that holds its folders, or in this window's current one.
pub(crate) fn open_thread(thread_id: ThreadId, window: &mut Window, cx: &mut App) {
    let Some(current) = window.window_handle().downcast::<MultiWorkspace>() else {
        return;
    };
    // Deferred because the current window is being updated, and cannot be read until that ends.
    cx.defer(move |cx| {
        open_thread_in_its_window(thread_id, current, cx).log_err();
    });
}

pub(crate) fn open_thread_in_its_window(
    thread_id: ThreadId,
    current: WindowHandle<MultiWorkspace>,
    cx: &mut App,
) -> Result<()> {
    let metadata = ThreadMetadataStore::global(cx)
        .read(cx)
        .entry(thread_id)
        .cloned();

    let other_windows = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<MultiWorkspace>())
        .filter(|window| *window != current);
    let mut open_in = None;
    let mut belongs_in = None;
    for window in std::iter::once(current).chain(other_windows) {
        let Ok(multi_workspace) = window.read(cx) else {
            continue;
        };
        for workspace in multi_workspace.workspaces() {
            let is_thread = |view: &Entity<ConversationView>| view.read(cx).thread_id == thread_id;
            let tab = workspace
                .read(cx)
                .items_of_type::<ConversationView>(cx)
                .find(is_thread);
            let in_panel = workspace
                .read(cx)
                .panel::<AgentPanel>(cx)
                .is_some_and(|panel| panel.read(cx).conversation_views().iter().any(is_thread));
            if open_in.is_none() && (tab.is_some() || in_panel) {
                open_in = Some((window, workspace.clone(), tab));
            }
        }
        belongs_in = belongs_in.or_else(|| {
            let metadata = metadata.as_ref()?;
            let workspace = multi_workspace.workspace_for_paths(
                metadata.folder_paths(),
                metadata.remote_connection.as_ref(),
                cx,
            )?;
            Some((window, workspace, None))
        });
    }
    ensure!(
        metadata.is_some() || open_in.is_some(),
        "the thread no longer exists"
    );
    // Not used when the thread is already open.
    let agent = metadata
        .as_ref()
        .map(|metadata| Agent::from(metadata.agent_id.clone()))
        .unwrap_or_default();
    let (window, workspace, tab) = match open_in.or(belongs_in) {
        Some(target) => target,
        None => (current, current.read(cx)?.workspace().clone(), None),
    };

    window.update(cx, |multi_workspace, window, cx| {
        window.activate_window();
        multi_workspace.activate(workspace.clone(), None, window, cx);
        multi_workspace.retain_active_workspace(cx);
        workspace.update(cx, |workspace, cx| {
            if let Some(tab) = tab {
                workspace.activate_item(&tab, true, true, window, cx);
                return Ok(());
            }
            let panel = workspace
                .focus_panel::<AgentPanel>(window, cx)
                .context("the agent panel is not loaded")?;
            panel.update(cx, |panel, cx| {
                panel.load_agent_thread(
                    agent,
                    thread_id,
                    None,
                    None,
                    true,
                    AgentThreadSource::AgentPanel,
                    window,
                    cx,
                )
            });
            Ok(())
        })
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workflow() -> Value {
        json!({
            "root": "r",
            "nodes": [
                { "id": "r", "parent_thread_id": null, "kind": "thread", "title": "Root",
                  "agent": agent::ZED_AGENT_ID.to_string(), "model": "Claude Opus 5.5",
                  "status": "running" },
                { "id": "c", "parent_thread_id": "r", "kind": "thread", "title": "Child",
                  "agent": "claude-code", "status": "waiting_for_confirmation" },
                { "id": "s", "parent_thread_id": "c", "kind": "subagent", "title": "Research",
                  "agent": "zed-agent", "status": "failed" },
            ],
        })
    }

    fn workflow_surface() -> String {
        let nodes = workflow()["nodes"].as_array().cloned().unwrap_or_default();
        surface_jsonl("Workflow", vec![(None, nodes)])
    }

    fn surface_nodes(text: &str) -> Vec<Value> {
        let message: Value = serde_json::from_str(text.trim()).expect("one JSON line");
        message["createSurface"]["dataModel"]["sections"][0]["nodes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn scenario_the_graph_shows_every_thread_with_its_parent_and_status() {
        let nodes = surface_nodes(&workflow_surface());
        let summary: Vec<(&str, Option<&str>, &str, &str)> = nodes
            .iter()
            .map(|node| {
                (
                    node["label"].as_str().unwrap_or_default(),
                    node["parentId"].as_str(),
                    node["sublabel"].as_str().unwrap_or_default(),
                    node["status"].as_str().unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("Root", None, "Zed Agent · Claude Opus 5.5", "running"),
                ("Child", Some("r"), "claude-code", "needs_approval"),
                ("Research", Some("c"), "subagent", "failed"),
            ]
        );
    }

    #[test]
    fn scenario_clicking_a_subagent_opens_its_parent_thread() {
        let nodes = surface_nodes(&workflow_surface());
        let opens = |index: usize| nodes[index]["action"]["context"]["thread_id"].clone();
        assert_eq!(opens(1), json!("c"));
        assert_eq!(opens(2), json!("c"));
        assert!(
            nodes
                .iter()
                .all(|node| node["action"]["name"] == "open_thread")
        );
    }

    #[test]
    fn the_surface_parses_without_errors() {
        let mut store = a2ui_preview::SurfaceStore::default();
        assert_eq!(store.apply_jsonl(&workflow_surface()), Vec::new());
        assert!(store.surface(SURFACE_ID).is_some());
    }

    #[test]
    fn scenario_the_overview_has_a_heading_and_a_graph_per_project() {
        let nodes = workflow()["nodes"].as_array().cloned().unwrap_or_default();
        let text = surface_jsonl(
            "Agents",
            vec![
                (Some("app".to_string()), nodes[..1].to_vec()),
                (Some("docs".to_string()), nodes[1..].to_vec()),
            ],
        );
        let mut store = a2ui_preview::SurfaceStore::default();
        assert_eq!(store.apply_jsonl(&text), Vec::new());
        let message: Value = serde_json::from_str(text.trim()).expect("one JSON line");
        let surface = &message["createSurface"];
        assert_eq!(
            surface["components"][0]["children"],
            json!(["title", "heading-0", "graph-0", "heading-1", "graph-1"])
        );
        assert_eq!(surface["components"][1]["text"], "Agents");
        assert_eq!(surface["components"][2]["text"], "app");
        assert_eq!(
            surface["dataModel"]["sections"][1]["nodes"][0]["label"],
            "Child"
        );
    }

    #[test]
    fn scenario_an_empty_overview_says_so() {
        let text = surface_jsonl("Agents", Vec::new());
        let mut store = a2ui_preview::SurfaceStore::default();
        assert_eq!(store.apply_jsonl(&text), Vec::new());
        assert!(
            text.contains("No agent threads in the last 24 hours."),
            "{text}"
        );
    }

    #[test]
    fn unknown_statuses_are_idle() {
        assert_eq!(graph_status("idle"), "idle");
        assert_eq!(graph_status("something new"), "idle");
    }
}
