//! "Show Workflow Graph": the workflow the active thread belongs to, drawn in
//! the A2UI preview pane and kept up to date while the tab is open.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use a2ui_preview::preview_view::A2uiPreviewView;
use a2ui_preview::{ActionEvent, ActionHandler};
use anyhow::{Context as _, Result};
use gpui::{App, Context, Entity, Global, WeakEntity, Window};
use language::Buffer;
use serde_json::{Value, json};
use util::ResultExt as _;
use workspace::{MultiWorkspace, Workspace};

use crate::thread_metadata_store::{ThreadId, ThreadMetadataStore};
use crate::{Agent, AgentPanel, AgentThreadSource, ShowWorkflowGraph};

const SURFACE_ID: &str = "workflow";
// shortcut: polls instead of observing every thread in the tree; switch to
// subscriptions if a second is too slow or the trees get large.
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

struct OpenWorkflowGraph {
    view: WeakEntity<A2uiPreviewView>,
    buffer: WeakEntity<Buffer>,
}

#[derive(Default)]
struct OpenWorkflowGraphs(HashMap<ThreadId, OpenWorkflowGraph>);
impl Global for OpenWorkflowGraphs {}

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &ShowWorkflowGraph, window, cx| {
            show_workflow_graph(workspace, window, cx).log_err();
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

    let text = surface_jsonl(&workflow_of(root, cx));
    let existing = cx
        .try_global::<OpenWorkflowGraphs>()
        .and_then(|open| open.0.get(&root))
        .and_then(|graph| Some((graph.view.upgrade()?, graph.buffer.upgrade()?)));
    if let Some((view, buffer)) = existing
        && workspace.activate_item(&view, true, true, window, cx)
    {
        set_text_if_changed(&buffer, text, cx);
        return Ok(());
    }

    let buffer = workspace.project().update(cx, |project, cx| {
        project.create_local_buffer(&text, None, false, cx)
    });
    let view = A2uiPreviewView::new(buffer.clone(), cx);
    let handler = open_thread_handler(cx.weak_entity());
    view.update(cx, |view, cx| view.set_action_handler(Some(handler), cx));
    cx.default_global::<OpenWorkflowGraphs>().0.insert(
        root,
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
                let text = surface_jsonl(&workflow_of(root, cx));
                set_text_if_changed(&buffer, text, cx);
            });
        }
    })
    .detach();
    Ok(())
}

#[cfg(test)]
pub(crate) fn open_graph_text(root: ThreadId, cx: &App) -> Option<String> {
    let buffer = cx
        .global::<OpenWorkflowGraphs>()
        .0
        .get(&root)?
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

fn workflow_of(thread_id: ThreadId, cx: &App) -> Value {
    crate::thread_control::workflow(thread_id, &|_| true, cx)
}

/// The A2UI surface for a `get_workflow` result: a title and one
/// `WorkflowGraph`, whose nodes open their thread when clicked.
fn surface_jsonl(workflow: &Value) -> String {
    let empty = Vec::new();
    let nodes: Vec<Value> = workflow["nodes"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .map(|node| {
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
        })
        .collect();
    let create = json!({
        "version": "1.0",
        "createSurface": {
            "surfaceId": SURFACE_ID,
            "dataModel": { "nodes": nodes },
            "components": [
                { "id": "root", "component": "Column", "children": ["title", "graph"] },
                { "id": "title", "component": "Title", "text": "Workflow" },
                { "id": "graph", "component": "WorkflowGraph", "nodes": { "@path": "/nodes" } },
            ],
        },
    });
    format!("{create}\n")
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

fn open_thread_handler(workspace: WeakEntity<Workspace>) -> ActionHandler {
    Rc::new(
        move |event: &ActionEvent, window: &mut Window, cx: &mut App| {
            if event.name != "open_thread" {
                return;
            }
            let Some(thread_key) = event.context.get("thread_id").and_then(Value::as_str) else {
                return;
            };
            open_thread(&workspace, thread_key, window, cx).log_err();
        },
    )
}

/// Opens the thread in the agent panel of the workspace that holds its
/// folders, which may be another workspace in this window (for example one
/// `create_thread` made in a new git worktree).
fn open_thread(
    workspace: &WeakEntity<Workspace>,
    thread_key: &str,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let metadata = ThreadMetadataStore::global(cx)
        .read(cx)
        .entries()
        .find(|metadata| metadata.thread_id.to_key_string() == thread_key)
        .cloned()
        .with_context(|| format!("no thread with id {thread_key}"))?;
    let multi_workspace = window.root::<MultiWorkspace>().flatten();
    let target = multi_workspace
        .as_ref()
        .and_then(|multi_workspace| {
            multi_workspace.read(cx).workspace_for_paths(
                metadata.folder_paths(),
                metadata.remote_connection.as_ref(),
                cx,
            )
        })
        .or_else(|| workspace.upgrade())
        .context("the workspace was closed")?;
    if let Some(multi_workspace) = multi_workspace {
        let source = workspace.clone();
        multi_workspace.update(cx, |multi_workspace, cx| {
            multi_workspace.activate(target.clone(), Some(source), window, cx)
        });
    }
    target.update(cx, |workspace, cx| {
        let panel = workspace
            .focus_panel::<AgentPanel>(window, cx)
            .context("the agent panel is not loaded")?;
        panel.update(cx, |panel, cx| {
            panel.load_agent_thread(
                Agent::from(metadata.agent_id.clone()),
                metadata.thread_id,
                None,
                None,
                true,
                AgentThreadSource::AgentPanel,
                window,
                cx,
            )
        });
        anyhow::Ok(())
    })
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

    fn surface_nodes(text: &str) -> Vec<Value> {
        let message: Value = serde_json::from_str(text.trim()).expect("one JSON line");
        message["createSurface"]["dataModel"]["nodes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn scenario_the_graph_shows_every_thread_with_its_parent_and_status() {
        let nodes = surface_nodes(&surface_jsonl(&workflow()));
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
        let nodes = surface_nodes(&surface_jsonl(&workflow()));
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
        assert_eq!(store.apply_jsonl(&surface_jsonl(&workflow())), Vec::new());
        assert!(store.surface(SURFACE_ID).is_some());
    }

    #[test]
    fn unknown_statuses_are_idle() {
        assert_eq!(graph_status("idle"), "idle");
        assert_eq!(graph_status("something new"), "idle");
    }
}
