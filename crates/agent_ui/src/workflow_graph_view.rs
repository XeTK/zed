//! "Show Workflow Graph" (the workflow the active thread belongs to) and
//! "Show Agents Overview" (every recent workflow, by project), drawn in the
//! A2UI preview pane and kept up to date while the tab is open.

use std::collections::{BTreeMap, HashMap, HashSet};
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

use crate::thread_control::claims;
use crate::thread_lineage::ThreadLineage;
use crate::thread_metadata_store::{ThreadId, ThreadMetadata, ThreadMetadataStore};
use crate::{
    Agent, AgentPanel, AgentThreadSource, ConversationView, ShowAgentsOverview, ShowWorkflowGraph,
};

const SURFACE_ID: &str = "workflow";
const OVERVIEW_HOURS: i64 = 24;
const MESSAGE_PREVIEW_CHARS: usize = 160;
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

/// Opens the graph of what the overseer is orchestrating, in this window's current workspace.
pub(crate) fn show_overseer_graph(window: &mut Window, cx: &mut App) {
    let Some(overseer) = crate::overseer::saved_overseer(cx) else {
        return;
    };
    let Some(window) = window.window_handle().downcast::<MultiWorkspace>() else {
        return;
    };
    // Deferred because the window is being updated right now.
    cx.defer(move |cx| {
        window
            .update(cx, |multi_workspace, window, cx| {
                multi_workspace
                    .workspace()
                    .clone()
                    .update(cx, |workspace, cx| {
                        show_graph(GraphKey::Workflow(overseer), workspace, window, cx)
                    });
            })
            .log_err();
    });
}

/// The overseer at the root, the threads it drives below it, and a line on each of those.
fn overseer_surface(overseer: ThreadId, cx: &App) -> String {
    let include = |_: &ThreadMetadata| true;
    let store = ThreadMetadataStore::global(cx).read(cx);
    let mut threads = ThreadLineage::try_global(cx)
        .map(|lineage| lineage.read(cx).orchestrated(overseer))
        .unwrap_or_default();
    threads.sort_by_key(|thread| {
        store
            .entry(thread.thread_id)
            .and_then(|metadata| metadata.created_at)
    });

    // Only the overseer's own node: what it starts is recorded as orchestrated, not as lineage.
    let mut nodes = crate::thread_control::subtree(overseer, &include, cx);
    let mut seen: HashSet<String> = nodes
        .iter()
        .filter_map(|node| node["id"].as_str().map(str::to_string))
        .collect();
    let overseer_key = overseer.to_key_string();
    let mut details = vec![json!({
        "id": "heading-threads", "component": "Heading", "text": "Threads",
    })];
    for (index, thread) in threads.iter().enumerate() {
        let id = thread.thread_id.to_key_string();
        let Some(metadata) = store.entry(thread.thread_id) else {
            continue;
        };
        let holder = claims::holder(thread.thread_id, cx);
        let relation = if thread.started {
            "started"
        } else {
            "existing"
        };
        let claim_ended = thread.claimed && holder.is_none();
        for mut node in crate::thread_control::subtree(thread.thread_id, &include, cx) {
            let Some(node_id) = node["id"].as_str().map(str::to_string) else {
                continue;
            };
            if node_id == id {
                node["relation"] = json!(if claim_ended {
                    format!("{relation}, claim ended")
                } else {
                    relation.to_string()
                });
            }
            if seen.insert(node_id.clone()) {
                if node_id == id {
                    node["parent_thread_id"] = json!(overseer_key);
                }
                nodes.push(node);
            }
        }
        let claim = match &holder {
            Some(holder) => format!("claimed by {holder}"),
            None if thread.claimed => "claim ended (past)".to_string(),
            None => "not claimed".to_string(),
        };
        let follow = follow_button(&format!("follow-{index}"), "Follow", &id);
        let message = thread.last_message.as_deref().map_or_else(
            || "no message from the overseer".to_string(),
            |message| format!("last message: {}", preview(message)),
        );
        details.push(json!({
            "id": format!("thread-{index}"),
            "component": "Text",
            "text": format!(
                "{} \u{2014} {relation} \u{b7} {claim} \u{b7} {message}",
                metadata.display_title()
            ),
        }));
        details.push(follow);
    }
    if details.len() == 1 {
        details.push(json!({
            "id": "no-threads",
            "component": "Text",
            "text": "The overseer has not started, claimed or messaged a thread.",
        }));
    }
    details.insert(
        0,
        follow_button("follow-overseer", "Follow the overseer", &overseer_key),
    );
    surface_jsonl("Overseer", vec![(None, fold_subagents(nodes, cx))], details)
}

fn follow_button(id: &str, label: &str, thread_id: &str) -> Value {
    json!({
        "id": id,
        "component": "Button",
        "label": label,
        "action": { "name": "follow", "context": { "thread_id": thread_id } },
    })
}

fn preview(message: &str) -> String {
    let line = message.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MESSAGE_PREVIEW_CHARS) {
        Some((end, _)) => format!("{}\u{2026}", &line[..end]),
        None => line,
    }
}

/// Subagent groups the person has opened, by the parent's node id.
#[derive(Default)]
struct ExpandedSubagents(HashSet<String>);
impl Global for ExpandedSubagents {}

/// A thread with a running subagent is running. Finished subagents are done, and are drawn as
/// one box for each parent until that box is clicked.
fn fold_subagents(mut nodes: Vec<Value>, cx: &App) -> Vec<Value> {
    let expanded = cx.try_global::<ExpandedSubagents>();
    let mut working = HashSet::new();
    let mut finished: BTreeMap<String, usize> = BTreeMap::new();
    for node in &mut nodes {
        if node["kind"] != "subagent" {
            continue;
        }
        let Some(parent) = node["parent_thread_id"].as_str().map(str::to_string) else {
            continue;
        };
        match node["status"].as_str() {
            Some("running") => {
                working.insert(parent);
            }
            Some("idle" | "done") => {
                node["status"] = json!("done");
                *finished.entry(parent).or_default() += 1;
            }
            _ => {}
        }
    }
    for node in &mut nodes {
        if node["status"] == "idle" && node["id"].as_str().is_some_and(|id| working.contains(id)) {
            node["status"] = json!("running");
        }
    }
    let is_expanded = |parent: &str| expanded.is_some_and(|expanded| expanded.0.contains(parent));
    nodes.retain(|node| {
        node["kind"] != "subagent"
            || node["status"] != "done"
            || node["parent_thread_id"].as_str().is_some_and(is_expanded)
    });
    for (parent, count) in finished {
        let title = if is_expanded(&parent) {
            "Hide finished".to_string()
        } else if count == 1 {
            "1 finished subagent".to_string()
        } else {
            format!("{count} finished subagents")
        };
        nodes.push(json!({
            "id": format!("{parent}:finished"),
            "parent_thread_id": parent,
            "kind": "finished_subagents",
            "title": title,
            "status": "done",
        }));
    }
    nodes
}

fn graph_text(key: GraphKey, cx: &App) -> String {
    match key {
        GraphKey::Workflow(root)
            if ThreadMetadataStore::global(cx)
                .read(cx)
                .entry(root)
                .is_some_and(|metadata| crate::overseer::is_overseer(&metadata.agent_id)) =>
        {
            overseer_surface(root, cx)
        }
        GraphKey::Workflow(root) => {
            let mut workflow = crate::thread_control::workflow(root, &|_| true, cx);
            let nodes = match workflow["nodes"].take() {
                Value::Array(nodes) => nodes,
                _ => Vec::new(),
            };
            let buttons = nodes
                .iter()
                .filter(|node| node["kind"] == "thread")
                .enumerate()
                .filter_map(|(index, node)| {
                    Some(follow_button(
                        &format!("follow-{index}"),
                        &format!("Follow {}", node["title"].as_str()?),
                        node["id"].as_str()?,
                    ))
                })
                .collect();
            surface_jsonl("Workflow", vec![(None, fold_subagents(nodes, cx))], buttons)
        }
        GraphKey::Overview => {
            let since = chrono::Utc::now() - chrono::Duration::hours(OVERVIEW_HOURS);
            let projects = crate::thread_control::recent_workflows(since, &|_| true, cx);
            surface_jsonl(
                "Agents",
                projects
                    .into_iter()
                    .map(|(project, nodes)| (Some(project), fold_subagents(nodes, cx)))
                    .collect(),
                Vec::new(),
            )
        }
    }
}

/// The A2UI surface for `get_workflow` nodes: a title, then for each section
/// an optional heading and a `WorkflowGraph` whose nodes open their thread
/// when clicked.
fn surface_jsonl(
    title: &str,
    sections: Vec<(Option<String>, Vec<Value>)>,
    details: Vec<Value>,
) -> String {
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
    for component in details {
        children.push(component["id"].clone());
        components.push(component);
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
    if node["kind"] == "finished_subagents" {
        return json!({
            "id": node["id"],
            "parentId": node["parent_thread_id"],
            "label": node["title"],
            "status": "done",
            "action": {
                "name": "toggle_subagents",
                "context": { "thread_id": node["parent_thread_id"] },
            },
        });
    }
    let sublabel = sublabel(node, is_subagent);
    let thread_id = (!is_subagent).then(|| &node["id"]);
    json!({
        "id": node["id"],
        "parentId": node["parent_thread_id"],
        "label": node["title"],
        "sublabel": match node["relation"].as_str() {
            Some(relation) => format!("{relation} \u{b7} {sublabel}"),
            None => sublabel,
        },
        "threadId": thread_id,
        "status": graph_status(node["status"].as_str().unwrap_or_default()),
        "action": { "name": "open_thread", "context": { "thread_id": thread_to_open } },
    })
}

/// "Zed Agent · Claude Opus 5.5". The model is unknown for a saved thread and for an agent that
/// does not report one.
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
        None => format!("{agent} · unknown model"),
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
        let Some(thread_key) = event.context.get("thread_id").and_then(Value::as_str) else {
            return;
        };
        if event.name == "toggle_subagents" {
            let expanded = &mut cx.default_global::<ExpandedSubagents>().0;
            if !expanded.remove(thread_key) {
                expanded.insert(thread_key.to_string());
            }
            return;
        }
        if !matches!(event.name.as_str(), "open_thread" | "follow") {
            return;
        }
        let thread_id = ThreadMetadataStore::global(cx)
            .read(cx)
            .entries()
            .map(|metadata| metadata.thread_id)
            .find(|thread_id| thread_id.to_key_string() == thread_key);
        match thread_id {
            Some(thread_id) if event.name == "follow" => {
                crate::follow_thread::start(thread_id, window, cx)
            }
            Some(thread_id) => open_thread(thread_id, window, cx),
            None => log::error!("no thread with id {thread_key}"),
        }
    })
}

/// Opens the thread where it already is, in any window, as a tab or in an agent panel. Otherwise
/// loads it in the workspace that holds its folders, or in this window's current one.
/// Without `focus`, it is shown but neither the window nor the thread takes the keyboard.
pub(crate) fn open_thread(thread_id: ThreadId, window: &mut Window, cx: &mut App) {
    let Some(current) = window.window_handle().downcast::<MultiWorkspace>() else {
        return;
    };
    // Deferred because the current window is being updated, and cannot be read until that ends.
    cx.defer(move |cx| {
        open_thread_in_its_window(thread_id, current, true, cx).log_err();
    });
}

pub(crate) fn open_thread_in_its_window(
    thread_id: ThreadId,
    current: WindowHandle<MultiWorkspace>,
    focus: bool,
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
        if focus {
            window.activate_window();
        }
        multi_workspace.activate(workspace.clone(), None, window, cx);
        multi_workspace.retain_active_workspace(cx);
        workspace.update(cx, |workspace, cx| {
            if let Some(tab) = tab {
                workspace.activate_item(&tab, focus, focus, window, cx);
                return Ok(());
            }
            if focus {
                workspace.focus_panel::<AgentPanel>(window, cx);
            } else {
                workspace.open_panel::<AgentPanel>(window, cx);
            }
            let panel = workspace
                .panel::<AgentPanel>(cx)
                .context("the agent panel is not loaded")?;
            panel.update(cx, |panel, cx| {
                panel.load_agent_thread(
                    agent,
                    thread_id,
                    None,
                    None,
                    focus,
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
        surface_jsonl("Workflow", vec![(None, nodes)], Vec::new())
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
                (
                    "Child",
                    Some("r"),
                    "claude-code · unknown model",
                    "needs_approval"
                ),
                ("Research", Some("c"), "subagent · unknown model", "failed"),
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
            Vec::new(),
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
        let text = surface_jsonl("Agents", Vec::new(), Vec::new());
        let mut store = a2ui_preview::SurfaceStore::default();
        assert_eq!(store.apply_jsonl(&text), Vec::new());
        assert!(
            text.contains("No agent threads in the last 24 hours."),
            "{text}"
        );
    }

    #[gpui::test]
    fn running_subagents_keep_their_thread_working_and_finished_ones_fold(
        cx: &mut gpui::TestAppContext,
    ) {
        let node = |id: &str, parent: Option<&str>, kind: &str, status: &str| json!({ "id": id, "parent_thread_id": parent, "kind": kind, "status": status });
        let nodes = vec![
            node("t", None, "thread", "idle"),
            node("a", Some("t"), "subagent", "running"),
            node("b", Some("t"), "subagent", "idle"),
            node("c", Some("t"), "subagent", "done"),
        ];
        let summary = |cx: &App| -> Vec<(String, String)> {
            fold_subagents(nodes.clone(), cx)
                .iter()
                .map(|node| {
                    let text = |key: &str| node[key].as_str().unwrap_or_default().to_string();
                    (text("id"), text("status"))
                })
                .collect()
        };
        let pair = |id: &str, status: &str| (id.to_string(), status.to_string());
        cx.update(|cx| {
            assert_eq!(
                summary(cx),
                [
                    pair("t", "running"),
                    pair("a", "running"),
                    pair("t:finished", "done")
                ]
            );
            cx.default_global::<ExpandedSubagents>()
                .0
                .insert("t".into());
            assert_eq!(summary(cx).len(), 5);
        });
    }

    #[test]
    fn unknown_statuses_are_idle() {
        assert_eq!(graph_status("idle"), "idle");
        assert_eq!(graph_status("something new"), "idle");
    }
}
