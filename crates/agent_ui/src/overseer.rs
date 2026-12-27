//! The overseer: one thread that watches the other agent threads. It is whichever thread runs on
//! the agent server named [`OVERSEER_AGENT_ID`] in `agent_servers`, so setting it up is a settings
//! entry. This module opens it, keeps track of its repeating check, and draws its sidebar row.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use acp_thread::{AcpThread, AcpThreadEvent, AgentThreadEntry, ToolCall, ToolCallStatus};
use agent_client_protocol::v2::schema as acp;
use anyhow::{Context as _, Result, ensure};
use chrono::{DateTime, Local, Utc};
use gpui::{App, AppContext as _, Context, Entity, Global, Task, WeakEntity, Window};
use project::{AgentId, agent_server_store::AllAgentServersSettings};
use serde_json::Value;
use settings::Settings as _;
use ui::{Tooltip, prelude::*};
use util::ResultExt as _;
use workspace::{MultiWorkspace, Workspace};

use crate::agent_panel::CreateThreadOptions;
use crate::thread_control::live_conversation_views;
use crate::thread_lineage::{Driven, ThreadLineage};
use crate::thread_metadata_store::{ThreadId, ThreadMetadataStore};
use crate::workflow_graph_view::{open_thread_in_its_window, show_overseer_graph};
use crate::{
    Agent, AgentPanel, AgentThreadSource, FollowOverseer, OpenOverseer, StopOverseerChecks,
};

pub const OVERSEER_AGENT_ID: &str = "Overseer";

// The names in claude-acp's private `_meta.claudeCode` payload, as claude-agent-acp 0.119.2 sends
// them (pinned in docs/fork/overseer.md). A newer adapter that renames one leaves the row stale.
const CLAUDE_CODE_META: &str = "claudeCode";
const TOOL_NAME: &str = "toolName";
const TOOL_RESPONSE: &str = "toolResponse";
const SCHEDULE_WAKEUP: &str = "ScheduleWakeup";
const CRON_CREATE: &str = "CronCreate";
const CRON_DELETE: &str = "CronDelete";
const SCHEDULED_FOR: &str = "scheduledFor";
const HUMAN_SCHEDULE: &str = "humanSchedule";
const RECURRING: &str = "recurring";
const JOB_ID: &str = "id";

// Claude Code keeps a pending wake-up when a turn is cancelled, so only the agent can end its loop.
const STOP_CHECKS_MESSAGE: &str = "Stop the repeating check: call ScheduleWakeup with stop set to true, and delete every job that CronList shows. Then say in one line that it has stopped.";

pub(crate) fn is_overseer(agent_id: &AgentId) -> bool {
    agent_id.as_ref() == OVERSEER_AGENT_ID
}

fn overseer_agent() -> Agent {
    Agent::from(AgentId::new(OVERSEER_AGENT_ID))
}

fn is_configured(cx: &App) -> bool {
    AllAgentServersSettings::get_global(cx).contains_key(OVERSEER_AGENT_ID)
}

struct GlobalOverseerChecks(Entity<OverseerChecks>);
impl Global for GlobalOverseerChecks {}

/// The repeating check the overseer has set up, read from the results of its scheduling tools.
#[derive(Default)]
pub struct OverseerChecks {
    thread: Option<WeakEntity<AcpThread>>,
    next_check: Option<DateTime<Utc>>,
    /// Recurring cron jobs by id, described as Claude Code does ("Every 20 minutes").
    recurring: BTreeMap<String, String>,
    /// Tools whose last result could not be read, so the row does not pass off stale state.
    unreadable: BTreeSet<String>,
    _forget_when_due: Option<Task<()>>,
    driving: Option<ThreadId>,
}

pub fn init(cx: &mut App) {
    let checks = cx.new(|_| OverseerChecks::default());
    cx.set_global(GlobalOverseerChecks(checks));

    cx.observe_new(|thread: &mut AcpThread, _, cx| {
        if !is_overseer(&thread.connection().agent_id()) || thread.parent_session_id().is_some() {
            return;
        }
        cx.subscribe_self(|thread, event, cx| {
            let entry = match event {
                AcpThreadEvent::NewEntry => thread.entries().last(),
                AcpThreadEvent::EntryUpdated(index) => thread.entries().get(*index),
                _ => None,
            };
            let Some(AgentThreadEntry::ToolCall(tool_call)) = entry else {
                return;
            };
            let Some(checks) = OverseerChecks::try_global(cx) else {
                return;
            };
            if let Some((target, driven)) = driven_by(tool_call) {
                record_driven(thread.session_id(), target, driven, &checks, cx);
            }
            let Some(meta) = &tool_call.meta else {
                return;
            };
            let thread = cx.weak_entity();
            checks.update(cx, |checks, cx| checks.note_tool_result(meta, thread, cx));
        })
        .detach();
        // Its process goes with the thread, and the pending wake-up goes with the process.
        cx.on_release(|_, cx| {
            if let Some(checks) = OverseerChecks::try_global(cx) {
                checks.update(cx, |checks, cx| {
                    if checks
                        .thread
                        .as_ref()
                        .is_some_and(|t| t.upgrade().is_none())
                    {
                        *checks = OverseerChecks {
                            driving: checks.driving,
                            ..Default::default()
                        };
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    })
    .detach();

    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace
            .register_action(|_, _: &OpenOverseer, window, cx| open_overseer(window, cx))
            .register_action(|_, _: &StopOverseerChecks, window, cx| stop_checks(window, cx));
    })
    .detach();
}

/// Which thread a finished thread-control call started, claimed or messaged. Reading a thread
/// drives nothing.
/// claude-acp names its tools in its own metadata.
pub(crate) fn tool_name(call: &ToolCall) -> Option<&str> {
    call.meta
        .as_ref()
        .and_then(|meta| meta.get(CLAUDE_CODE_META)?.get(TOOL_NAME)?.as_str())
        .or(call.tool_name.as_deref())
}

fn driven_by(call: &ToolCall) -> Option<(ThreadId, Driven)> {
    if !matches!(call.status(), ToolCallStatus::Completed) {
        return None;
    }
    let name = tool_name(call)?;
    let tool = name.strip_prefix("mcp__")?.rsplit("__").next()?;
    let input = call.raw_input.as_ref()?;
    let result = call.raw_output.as_ref().and_then(result_json);
    // A call that is still waiting for your answer succeeds, having done nothing yet.
    if result
        .as_ref()
        .is_some_and(|result| result["status"] == "waiting_for_approval")
    {
        return None;
    }
    let text = || input["text"].as_str().map(str::to_string);
    let (id, driven) = match tool {
        "create_thread" => (result?["id"].clone(), Driven::Started(text())),
        "claim_thread" => (input["id"].clone(), Driven::Claimed),
        "send_message" => (input["id"].clone(), Driven::Messaged(text())),
        _ => return None,
    };
    Some((serde_json::from_value(id).ok()?, driven))
}

/// An MCP result arrives as text, either bare or in content blocks.
fn result_json(output: &Value) -> Option<Value> {
    let text = match output {
        Value::String(text) => text.as_str(),
        Value::Array(blocks) => blocks.iter().find_map(|block| block["text"].as_str())?,
        _ => return Some(output.clone()),
    };
    serde_json::from_str(text).ok()
}

fn record_driven(
    session_id: &acp::SessionId,
    target: ThreadId,
    driven: Driven,
    checks: &Entity<OverseerChecks>,
    cx: &mut Context<AcpThread>,
) {
    let Some(overseer) = ThreadMetadataStore::global(cx)
        .read(cx)
        .entry_by_session(session_id)
        .map(|metadata| metadata.thread_id)
    else {
        return;
    };
    if let Some(lineage) = ThreadLineage::try_global(cx) {
        lineage.update(cx, |lineage, cx| {
            lineage.record_orchestrated(overseer, target, driven, cx)
        });
    }
    checks.update(cx, |checks, cx| {
        if checks.driving != Some(target) {
            checks.driving = Some(target);
            cx.notify();
        }
    });
}

impl OverseerChecks {
    /// The thread the overseer acted on last.
    pub(crate) fn driving(&self) -> Option<ThreadId> {
        self.driving
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalOverseerChecks>()
            .map(|global| global.0.clone())
    }

    /// Reads the structured result that claude-acp attaches to a finished tool call. Calls replayed
    /// from history do not carry it, which is right: their wake-ups ended with the old process.
    fn note_tool_result(
        &mut self,
        meta: &acp::Meta,
        thread: WeakEntity<AcpThread>,
        cx: &mut Context<Self>,
    ) {
        let tool = meta
            .get(CLAUDE_CODE_META)
            .and_then(|claude| claude[TOOL_NAME].as_str())
            .unwrap_or_default();
        match self.apply_tool_result(meta, cx) {
            Ok(false) => return,
            // Only the same tool can vouch for the state it failed to report.
            Ok(true) => {
                self.unreadable.remove(tool);
            }
            Err(error) => {
                log::error!("could not read the overseer's scheduling result: {error:#}");
                self.unreadable.insert(tool.to_string());
            }
        }
        self.thread = Some(thread);
        cx.notify();
    }

    /// Returns whether the result was one that changes the repeating check.
    fn apply_tool_result(&mut self, meta: &acp::Meta, cx: &mut Context<Self>) -> Result<bool> {
        let Some(claude) = meta.get(CLAUDE_CODE_META) else {
            return Ok(false);
        };
        // Updates for a call that has not finished carry no response yet.
        let Some(response) = claude.get(TOOL_RESPONSE) else {
            return Ok(false);
        };
        match claude[TOOL_NAME].as_str() {
            Some(SCHEDULE_WAKEUP) => {
                // Zero when the loop was stopped.
                let millis = response[SCHEDULED_FOR]
                    .as_f64()
                    .with_context(|| format!("{SCHEDULE_WAKEUP} result has no {SCHEDULED_FOR}"))?;
                self.next_check = DateTime::from_timestamp_millis(millis as i64)
                    .filter(|next_check| *next_check > Utc::now());
                self._forget_when_due = self.next_check.map(|next_check| {
                    let wait = (next_check - Utc::now()).to_std().unwrap_or(Duration::ZERO);
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(wait).await;
                        this.update(cx, |this, cx| {
                            this.next_check = None;
                            cx.notify();
                        })
                        .log_err();
                    })
                });
            }
            Some(CRON_CREATE) if response[RECURRING] == true => {
                let (Some(id), Some(schedule)) =
                    (response[JOB_ID].as_str(), response[HUMAN_SCHEDULE].as_str())
                else {
                    anyhow::bail!("{CRON_CREATE} result has no {JOB_ID} or {HUMAN_SCHEDULE}");
                };
                self.recurring.insert(id.to_string(), schedule.to_string());
            }
            Some(CRON_DELETE) => {
                let id = response[JOB_ID]
                    .as_str()
                    .with_context(|| format!("{CRON_DELETE} result has no {JOB_ID}"))?;
                self.recurring.remove(id);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// When the next check is, or `None` when nothing is scheduled.
    fn describe(&self) -> Option<String> {
        if !self.unreadable.is_empty() {
            return Some("Check status unknown".to_string());
        }
        if let Some(next_check) = self.next_check {
            let next_check = next_check.with_timezone(&Local);
            return Some(format!("Next check {}", next_check.format("%H:%M")));
        }
        (!self.recurring.is_empty()).then(|| {
            self.recurring
                .values()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        })
    }
}

/// Opens the overseer's thread wherever it is, or starts it in this window's current project.
pub fn open_overseer(window: &mut Window, cx: &mut App) {
    let Some(window) = window.window_handle().downcast::<MultiWorkspace>() else {
        return;
    };
    // Deferred because the window, and perhaps its workspace, is being updated right now.
    cx.defer(move |cx| {
        let saved = saved_overseer(cx);
        // A thread is only saved once its agent has connected, which can take a while.
        let existing = saved.or_else(|| {
            let overseer = overseer_agent();
            live_conversation_views(cx)
                .into_iter()
                .map(|(_, view)| view.read(cx))
                .find(|view| *view.agent_key() == overseer)
                .map(|view| view.thread_id)
        });
        if let Some(thread_id) = existing {
            open_thread_in_its_window(thread_id, window, true, cx).log_err();
            return;
        }
        window
            .update(cx, |multi_workspace, window, cx| {
                // Otherwise switching projects could drop this one, and the overseer with it.
                multi_workspace.retain_active_workspace(cx);
                let workspace = multi_workspace.workspace().clone();
                workspace.update(cx, |workspace, cx| {
                    if let Err(error) = start_overseer(workspace, window, cx) {
                        workspace.show_error(error, cx);
                    }
                });
            })
            .log_err();
    });
}

fn start_overseer(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Result<()> {
    ensure!(
        is_configured(cx),
        "To use the overseer, add an agent named \"{OVERSEER_AGENT_ID}\" to agent_servers in your settings."
    );
    ensure!(
        !workspace.root_paths(cx).is_empty(),
        "Open a project first: the overseer's thread is kept in one."
    );
    let panel = workspace
        .focus_panel::<AgentPanel>(window, cx)
        .context("the agent panel is not loaded")?;
    let agent = overseer_agent();
    panel.update(cx, |panel, cx| {
        // Unlike the panel's new-thread action, this leaves your default agent alone.
        let thread_id = panel.create_thread_with_options(
            CreateThreadOptions {
                agent: Some(agent.clone()),
                ..Default::default()
            },
            AgentThreadSource::AgentPanel,
            window,
            cx,
        );
        panel.load_agent_thread(
            agent,
            thread_id,
            None,
            None,
            true,
            AgentThreadSource::AgentPanel,
            window,
            cx,
        );
    });
    Ok(())
}

/// Asks the overseer to end its repeating check. The sidebar keeps showing the check until the
/// overseer's own tool call confirms that it is gone. An error from the send or its response is
/// shown in the window, so a stop that never reached the overseer is not silent.
pub fn stop_checks(window: &mut Window, cx: &mut App) {
    let Some(thread) = OverseerChecks::try_global(cx)
        .and_then(|checks| checks.read(cx).thread.as_ref()?.upgrade())
    else {
        return;
    };
    let Some(window) = window.window_handle().downcast::<MultiWorkspace>() else {
        return;
    };
    let submission = thread.update(cx, |thread, cx| {
        thread.send(vec![STOP_CHECKS_MESSAGE.into()], cx)
    });
    cx.spawn(async move |cx| {
        let Err(error) = submission.response.await else {
            return;
        };
        window
            .update(cx, |multi_workspace, _, cx| {
                multi_workspace
                    .workspace()
                    .update(cx, |workspace, cx| workspace.show_error(error, cx));
            })
            .log_err();
    })
    .detach();
}

/// The overseer's saved thread, the one it used last if there are several.
pub(crate) fn saved_overseer(cx: &App) -> Option<ThreadId> {
    ThreadMetadataStore::global(cx)
        .read(cx)
        .entries()
        .filter(|metadata| is_overseer(&metadata.agent_id) && !metadata.archived)
        .max_by_key(|metadata| metadata.interacted_at.unwrap_or(metadata.updated_at))
        .map(|metadata| metadata.thread_id)
}

/// The row pinned above the threads in the sidebar, once the overseer is set up in settings.
pub fn render_sidebar_row(cx: &App) -> Option<impl IntoElement> {
    if !is_configured(cx) {
        return None;
    }
    let schedule = OverseerChecks::try_global(cx).and_then(|checks| checks.read(cx).describe());
    Some(
        h_flex()
            .debug_selector(|| "overseer-row".into())
            .p_1()
            .gap_1()
            .justify_between()
            .border_b_1()
            .border_color(cx.theme().colors().border)
            .child(
                Button::new("open-overseer", "Overseer")
                    .start_icon(Icon::new(IconName::Eye).size(IconSize::Small))
                    .tooltip(|_, cx| Tooltip::for_action("Open the Overseer", &OpenOverseer, cx))
                    .on_click(|_, window, cx| open_overseer(window, cx)),
            )
            .child(div().flex_1())
            .when(saved_overseer(cx).is_some(), |row| {
                row.child(
                    IconButton::new("follow-overseer", IconName::Crosshair)
                        .icon_size(IconSize::Small)
                        .tooltip(|_, cx| {
                            Tooltip::for_action("Follow the Overseer", &FollowOverseer, cx)
                        })
                        .on_click(|_, window, cx| {
                            if let Some(overseer) = saved_overseer(cx) {
                                crate::follow_thread::start(overseer, window, cx);
                            }
                        }),
                )
                .child(
                    IconButton::new("show-overseer-workflow", IconName::GitGraph)
                        .icon_size(IconSize::Small)
                        .tooltip(Tooltip::text("Show What the Overseer Is Running"))
                        .on_click(|_, window, cx| show_overseer_graph(window, cx)),
                )
            })
            .when_some(schedule, |row, schedule| {
                row.child(
                    h_flex()
                        .min_w_0()
                        .gap_1()
                        .child(
                            Label::new(schedule)
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        )
                        .child(
                            IconButton::new("stop-overseer-checks", IconName::Stop)
                                .icon_size(IconSize::Small)
                                .tooltip(|_, cx| {
                                    Tooltip::for_action(
                                        "Stop the Repeating Check",
                                        &StopOverseerChecks,
                                        cx,
                                    )
                                })
                                .on_click(|_, window, cx| stop_checks(window, cx)),
                        ),
                )
            }),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_support::{
        active_session_id, active_thread_id, open_thread_with_connection,
        open_thread_with_custom_connection, send_message,
    };
    use crate::workflow_graph_view::GraphKey;
    use acp_thread::StubAgentConnection;
    use agent_client_protocol::v1::schema as acp_v1;
    use agent_settings::AgentSettings;
    use fs::FakeFs;
    use gpui::{TestAppContext, VisualTestContext};
    use project::Project;
    use serde_json::json;
    use settings::SettingsStore;
    use std::path::Path;

    pub(crate) fn agent(id: &str) -> StubAgentConnection {
        let connection = StubAgentConnection::new()
            .with_agent_id(AgentId::new(id.to_string()))
            .with_supports_load_session(true);
        connection.set_next_prompt_updates(vec![update(json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": "Hi" },
        }))]);
        connection
    }

    pub(crate) fn update(update: Value) -> acp_v1::SessionUpdate {
        serde_json::from_value(update).expect("a valid session update")
    }

    pub(crate) async fn setup(
        folders: &[&str],
        cx: &mut TestAppContext,
    ) -> (
        Vec<(Entity<Workspace>, Entity<AgentPanel>)>,
        VisualTestContext,
    ) {
        crate::test_support::init_test(cx);
        cx.update(|cx| {
            agent::ThreadStore::init_global(cx);
            language_model::LanguageModelRegistry::test(cx);
            ThreadMetadataStore::init_global(cx);
            crate::thread_lineage::init(cx);
            init(cx);
        });
        let fs = FakeFs::new(cx.executor());
        cx.update(|cx| <dyn fs::Fs>::set_global(fs.clone(), cx));
        let mut projects = Vec::new();
        for folder in folders {
            fs.insert_tree(folder, json!({ "file.txt": "" })).await;
            projects.push(Project::test(fs.clone(), [Path::new(folder)], cx).await);
        }
        let first = projects.remove(0);
        let window = cx.add_window(|window, cx| MultiWorkspace::test_new(first, window, cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        let mut workspaces = vec![
            window
                .read_with(&cx, |multi_workspace, _| {
                    multi_workspace.workspace().clone()
                })
                .unwrap(),
        ];
        for project in projects {
            workspaces.push(
                window
                    .update(&mut cx, |multi_workspace, window, cx| {
                        multi_workspace.test_add_workspace(project, window, cx)
                    })
                    .unwrap(),
            );
        }
        let workspaces = workspaces
            .into_iter()
            .map(|workspace| {
                let panel = workspace.update_in(&mut cx, |workspace, window, cx| {
                    let panel = cx.new(|cx| AgentPanel::test_new(workspace, window, cx));
                    workspace.add_panel(panel.clone(), window, cx);
                    panel
                });
                (workspace, panel)
            })
            .collect();
        cx.run_until_parked();
        (workspaces, cx)
    }

    /// The updates claude-acp 0.119.2 sends for a finished tool call. The last one replaces the
    /// metadata, dropping the structured result.
    fn run_tool(
        connection: &StubAgentConnection,
        panel: &Entity<AgentPanel>,
        id: &str,
        name: &str,
        response: Value,
        cx: &mut VisualTestContext,
    ) {
        let session_id = active_session_id(panel, cx);
        for value in [
            json!({ "sessionUpdate": "tool_call", "toolCallId": id, "title": name,
                "status": "pending", "_meta": { "claudeCode": { "toolName": name } } }),
            json!({ "sessionUpdate": "tool_call_update", "toolCallId": id,
                "_meta": { "claudeCode": { "toolName": name, "toolResponse": response } } }),
            json!({ "sessionUpdate": "tool_call_update", "toolCallId": id, "status": "completed",
                "_meta": { "claudeCode": { "toolName": name } } }),
        ] {
            cx.update(|_, cx| connection.send_update(session_id.clone(), update(value), cx));
        }
        cx.run_until_parked();
    }

    pub(crate) fn run_thread_tool(
        connection: &StubAgentConnection,
        panel: &Entity<AgentPanel>,
        id: &str,
        tool: &str,
        input: Value,
        output: Value,
        cx: &mut VisualTestContext,
    ) {
        let session_id = active_session_id(panel, cx);
        let meta = json!({ "claudeCode": { "toolName": format!("mcp__zed-a2ui__{tool}") } });
        for value in [
            json!({ "sessionUpdate": "tool_call", "toolCallId": id, "title": tool,
                "status": "pending", "rawInput": input, "_meta": meta }),
            json!({ "sessionUpdate": "tool_call_update", "toolCallId": id, "status": "completed",
                "rawOutput": [{ "type": "text", "text": output.to_string() }], "_meta": meta }),
        ] {
            cx.update(|_, cx| connection.send_update(session_id.clone(), update(value), cx));
        }
        cx.run_until_parked();
    }

    fn graph(cx: &mut VisualTestContext) -> Value {
        cx.update(show_overseer_graph);
        cx.run_until_parked();
        let overseer = cx.update(|_, cx| saved_overseer(cx).expect("an overseer thread"));
        let text = cx.update(|_, cx| {
            crate::workflow_graph_view::open_graph_text(GraphKey::Workflow(overseer), cx)
                .expect("the graph is open")
        });
        serde_json::from_str(text.trim()).expect("one JSON line")
    }

    #[gpui::test]
    async fn test_the_graph_shows_what_the_overseer_drives(cx: &mut TestAppContext) {
        let (workspaces, mut cx) = setup(&["/project"], cx).await;
        let cx = &mut cx;
        let panel = &workspaces[0].1;

        let mut threads = Vec::new();
        for _ in 0..3 {
            open_thread_with_custom_connection(panel, agent("claude-acp"), cx);
            send_message(panel, cx);
            threads.push(active_thread_id(panel, cx).to_key_string());
        }
        let [started, existing, read] = threads.as_slice() else {
            panic!("three threads");
        };
        let overseer = agent(OVERSEER_AGENT_ID);
        open_thread_with_custom_connection(panel, overseer.clone(), cx);
        send_message(panel, cx);

        let done = json!({});
        let input = json!({ "project": "/project", "text": "Fix it" });
        let created = json!({ "created": true, "id": started });
        run_thread_tool(&overseer, panel, "a", "create_thread", input, created, cx);
        let input = json!({ "id": existing });
        run_thread_tool(
            &overseer,
            panel,
            "b",
            "claim_thread",
            input,
            done.clone(),
            cx,
        );
        let input = json!({ "id": existing, "text": "Run the\ntests" });
        run_thread_tool(
            &overseer,
            panel,
            "c",
            "send_message",
            input,
            done.clone(),
            cx,
        );
        let input = json!({ "id": read });
        run_thread_tool(&overseer, panel, "d", "get_thread", input.clone(), done, cx);
        let waiting = json!({ "status": "waiting_for_approval" });
        run_thread_tool(&overseer, panel, "e", "claim_thread", input, waiting, cx);

        let surface = graph(cx);
        let nodes = surface["createSurface"]["dataModel"]["sections"][0]["nodes"]
            .as_array()
            .expect("nodes");
        let ids: Vec<&str> = nodes
            .iter()
            .filter_map(|node| node["id"].as_str())
            .collect();
        assert_eq!(ids[1..], [started.as_str(), existing.as_str()]);
        let sublabel = |index: usize| nodes[index]["sublabel"].as_str().unwrap_or_default();
        assert!(
            sublabel(1).starts_with("started \u{b7} "),
            "{}",
            sublabel(1)
        );
        assert!(
            sublabel(2).starts_with("existing, claim ended \u{b7} "),
            "{}",
            sublabel(2)
        );
        let details = surface["createSurface"]["components"].to_string();
        assert!(details.contains("claim ended (past)"), "{details}");
        assert!(details.contains("last message: Run the tests"), "{details}");
        cx.update(|_, cx| {
            let driving = OverseerChecks::try_global(cx).and_then(|c| c.read(cx).driving());
            assert_eq!(driving.map(|id| id.to_key_string()), Some(existing.clone()));
        });
    }

    fn schedule(cx: &mut VisualTestContext) -> Option<String> {
        cx.update(|_, cx| OverseerChecks::try_global(cx).unwrap().read(cx).describe())
    }

    #[gpui::test]
    async fn test_the_next_check_follows_the_overseers_scheduling_tools(cx: &mut TestAppContext) {
        let (workspaces, mut cx) = setup(&["/project"], cx).await;
        let cx = &mut cx;
        let panel = &workspaces[0].1;

        let other = agent("claude-acp");
        open_thread_with_custom_connection(panel, other.clone(), cx);
        send_message(panel, cx);
        let soon = Utc::now() + chrono::Duration::minutes(20);
        let wakeup = json!({ "scheduledFor": soon.timestamp_millis() });
        run_tool(&other, panel, "a", "ScheduleWakeup", wakeup.clone(), cx);
        assert_eq!(
            schedule(cx),
            None,
            "another thread's loop is not the overseer's"
        );

        let overseer = agent(OVERSEER_AGENT_ID);
        open_thread_with_custom_connection(panel, overseer.clone(), cx);
        send_message(panel, cx);
        run_tool(&overseer, panel, "b", "ScheduleWakeup", wakeup.clone(), cx);
        let expected = format!("Next check {}", soon.with_timezone(&Local).format("%H:%M"));
        assert_eq!(schedule(cx).as_deref(), Some(expected.as_str()));

        // Stopping reports a time of zero.
        run_tool(
            &overseer,
            panel,
            "c",
            "ScheduleWakeup",
            json!({ "scheduledFor": 0, "stopped": true }),
            cx,
        );
        assert_eq!(schedule(cx), None);

        // The wake-up fires and nothing new is scheduled.
        run_tool(&overseer, panel, "d", "ScheduleWakeup", wakeup, cx);
        assert!(schedule(cx).is_some());
        cx.executor().advance_clock(Duration::from_secs(21 * 60));
        cx.run_until_parked();
        assert_eq!(schedule(cx), None);

        let job =
            json!({ "id": "d38c1a95", "humanSchedule": "Every 20 minutes", "recurring": true });
        run_tool(&overseer, panel, "e", "CronCreate", job, cx);
        assert_eq!(schedule(cx).as_deref(), Some("Every 20 minutes"));
        run_tool(
            &overseer,
            panel,
            "f",
            "CronDelete",
            json!({ "id": "d38c1a95" }),
            cx,
        );
        assert_eq!(schedule(cx), None);
    }

    #[gpui::test]
    async fn test_an_unreadable_scheduling_result_shows_on_the_row(cx: &mut TestAppContext) {
        let (workspaces, mut cx) = setup(&["/project"], cx).await;
        let cx = &mut cx;
        let panel = &workspaces[0].1;
        let overseer = agent(OVERSEER_AGENT_ID);
        open_thread_with_custom_connection(panel, overseer.clone(), cx);
        send_message(panel, cx);

        run_tool(&overseer, panel, "a", "ScheduleWakeup", json!({}), cx);
        assert_eq!(schedule(cx).as_deref(), Some("Check status unknown"));

        let job = json!({ "id": "a1", "humanSchedule": "Every hour", "recurring": true });
        run_tool(&overseer, panel, "c", "CronCreate", job, cx);
        assert_eq!(schedule(cx).as_deref(), Some("Check status unknown"));
        run_tool(
            &overseer,
            panel,
            "d",
            "CronDelete",
            json!({ "id": "a1" }),
            cx,
        );

        let wakeup = json!({ "scheduledFor": 0, "stopped": true });
        run_tool(&overseer, panel, "b", "ScheduleWakeup", wakeup, cx);
        assert_eq!(schedule(cx), None);
    }

    #[gpui::test]
    async fn test_stopping_asks_the_overseer(cx: &mut TestAppContext) {
        let (workspaces, mut cx) = setup(&["/project"], cx).await;
        let cx = &mut cx;
        let panel = &workspaces[0].1;
        let overseer = agent(OVERSEER_AGENT_ID);
        open_thread_with_custom_connection(panel, overseer.clone(), cx);
        send_message(panel, cx);
        let soon = Utc::now() + chrono::Duration::minutes(20);
        let wakeup = json!({ "scheduledFor": soon.timestamp_millis() });
        run_tool(&overseer, panel, "a", "ScheduleWakeup", wakeup, cx);

        cx.update(|window, cx| stop_checks(window, cx));
        cx.run_until_parked();
        let transcript = panel.read_with(cx, |panel, cx| {
            panel
                .active_agent_thread(cx)
                .unwrap()
                .read(cx)
                .to_markdown(cx)
        });
        assert!(transcript.contains(STOP_CHECKS_MESSAGE), "{transcript}");
        assert!(schedule(cx).is_some(), "shown until the overseer confirms");
    }

    #[gpui::test]
    async fn test_only_the_overseer_stays_loaded_while_idle_in_the_background(
        cx: &mut TestAppContext,
    ) {
        let (workspaces, mut cx) = setup(&["/project"], cx).await;
        let cx = &mut cx;
        let panel = &workspaces[0].1;
        cx.update(|_, cx| {
            let settings = AgentSettings {
                max_idle_retained_threads: 0,
                ..AgentSettings::get_global(cx).clone()
            };
            AgentSettings::override_global(settings, cx);
        });
        let mut opened = Vec::new();
        for id in [OVERSEER_AGENT_ID, "claude-acp", "last"] {
            open_thread_with_custom_connection(panel, agent(id), cx);
            send_message(panel, cx);
            opened.push(active_thread_id(panel, cx));
        }
        panel.read_with(cx, |panel, _| {
            assert!(panel.is_retained_thread(&opened[0]), "the overseer");
            assert!(!panel.is_retained_thread(&opened[1]), "an ordinary thread");
        });
    }

    #[gpui::test]
    async fn test_opening_the_overseer_goes_to_its_one_thread(cx: &mut TestAppContext) {
        let (workspaces, mut cx) = setup(&["/first", "/second"], cx).await;
        let cx = &mut cx;
        let (first, first_panel) = &workspaces[0];
        let (second, second_panel) = &workspaces[1];
        let overseer_threads = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                ThreadMetadataStore::global(cx)
                    .read(cx)
                    .entries()
                    .filter(|metadata| is_overseer(&metadata.agent_id))
                    .count()
            })
        };

        // Not set up in settings: nothing is started.
        cx.update(open_overseer);
        cx.run_until_parked();
        assert_eq!(overseer_threads(cx), 0);

        open_thread_with_custom_connection(first_panel, agent(OVERSEER_AGENT_ID), cx);
        send_message(first_panel, cx);
        let overseer = active_thread_id(first_panel, cx);
        open_thread_with_connection(first_panel, StubAgentConnection::new(), cx);
        assert_ne!(active_thread_id(first_panel, cx), overseer);

        cx.update(|window, cx| {
            let multi_workspace = window.root::<MultiWorkspace>().flatten().unwrap();
            multi_workspace.update(cx, |multi_workspace, cx| {
                multi_workspace.activate(second.clone(), None, window, cx)
            });
        });
        cx.update(open_overseer);
        cx.run_until_parked();

        assert_eq!(active_thread_id(first_panel, cx), overseer);
        cx.update(|window, cx| {
            let multi_workspace = window.root::<MultiWorkspace>().flatten().unwrap();
            assert_eq!(multi_workspace.read(cx).workspace(), first);
        });
        second_panel.read_with(cx, |panel, cx| {
            assert_ne!(
                panel.active_thread_id(cx),
                Some(overseer),
                "not loaded twice"
            );
        });
        assert_eq!(overseer_threads(cx), 1);
    }

    #[gpui::test]
    async fn test_opening_the_overseer_starts_it_once(cx: &mut TestAppContext) {
        let (workspaces, mut cx) = setup(&["/project"], cx).await;
        let cx = &mut cx;
        let panel = &workspaces[0].1;
        cx.update(|_, cx| {
            cx.update_global::<SettingsStore, _>(|store, cx| {
                store
                    .set_user_settings(
                        r#"{"agent_servers": {"Overseer": {"type": "custom", "command": "/fake"}}}"#,
                        cx,
                    )
                    .unwrap();
            });
        });
        cx.run_until_parked();
        cx.update(open_overseer);
        cx.run_until_parked();
        let started = active_thread_id(panel, cx);
        panel.read_with(cx, |panel, cx| {
            assert_eq!(
                panel
                    .active_conversation_view()
                    .unwrap()
                    .read(cx)
                    .agent_key(),
                &overseer_agent()
            );
        });
        cx.update(open_overseer);
        cx.run_until_parked();
        assert_eq!(active_thread_id(panel, cx), started);
    }

    #[gpui::test]
    async fn test_a_thread_link_opens_an_external_agents_thread_in_its_project(
        cx: &mut TestAppContext,
    ) {
        let (workspaces, mut cx) = setup(&["/first", "/second"], cx).await;
        let cx = &mut cx;
        let (first, first_panel) = &workspaces[0];
        let (second, second_panel) = &workspaces[1];
        open_thread_with_custom_connection(second_panel, agent("claude-acp"), cx);
        send_message(second_panel, cx);
        let target = active_thread_id(second_panel, cx);

        let listed = crate::thread_control::handle_request(
            "list_threads",
            json!({}),
            &mut cx.update(|_, cx| cx.to_async()),
        )
        .await
        .unwrap();
        let link = listed["threads"][0]["link"].as_str().unwrap().to_string();

        cx.update(|window, cx| {
            let multi_workspace = window.root::<MultiWorkspace>().flatten().unwrap();
            multi_workspace.update(cx, |multi_workspace, cx| {
                multi_workspace.activate(first.clone(), None, window, cx)
            });
        });
        cx.update(|window, cx| {
            crate::conversation_view::open_link(link.into(), &first.downgrade(), window, cx)
        });
        cx.run_until_parked();

        cx.update(|window, cx| {
            let multi_workspace = window.root::<MultiWorkspace>().flatten().unwrap();
            assert_eq!(multi_workspace.read(cx).workspace(), second);
        });
        assert_eq!(active_thread_id(second_panel, cx), target);
        first_panel.read_with(cx, |panel, cx| {
            assert_ne!(panel.active_thread_id(cx), Some(target));
        });
    }
}
