//! The things the control server can do to threads. Every one checks its
//! permission first, and an `ask` permission waits for you in Zed.

use super::approval::ApprovalRequest;
use super::claims::{self, DEFAULT_CLAIM, MAX_CLAIM};
use super::model;
use super::policy::{
    Approval, Capability, Policy, authorize, authorize_in_modal, ensure_not_denied,
};
use super::{find_thread_metadata, live_conversation_views, truncate_for_prompt};
use crate::agent_panel::CreateThreadOptions;
use crate::conversation_view::ConversationView;
use crate::thread_metadata_store::{ThreadId, ThreadMetadata, ThreadMetadataStore};
use crate::{Agent, AgentInitialContent, AgentPanel, AgentThreadSource};
use acp_thread::ThreadStatus;
use agent_client_protocol::v2::schema as acp_v2;
use agent_settings::AgentSettings;
use anyhow::{Context as _, Result, anyhow, bail};
use gpui::{AsyncApp, Entity, Task, WindowHandle};
use project::{AgentId, agent_server_store::AllAgentServersSettings};
use serde::Deserialize;
use serde_json::{Value, json};
use settings::Settings as _;
use std::time::Duration;
use workspace::MultiWorkspace;

const MAX_MESSAGE_CHARS: usize = 100_000;
const OPEN_THREAD_TIMEOUT: Duration = Duration::from_secs(20);

fn parse<T: for<'de> Deserialize<'de>>(params: Value, what: &str) -> Result<T> {
    serde_json::from_value(params).with_context(|| format!("{what} was given the wrong arguments"))
}

pub(super) fn client_of(params: &Value) -> String {
    params["_client"]
        .as_str()
        .unwrap_or("an MCP client")
        .to_string()
}

/// The bridge process that sent the request, if it said. Unlike the client's
/// name, another program cannot guess it.
fn session_of(params: &Value) -> Option<&str> {
    params["_session"].as_str()
}

/// A thread another program is driving must not be changed by a different one.
fn ensure_not_driven_by_another(
    metadata: &ThreadMetadata,
    params: &Value,
    cx: &mut AsyncApp,
) -> Result<()> {
    let client = client_of(params);
    match cx.update(|cx| claims::holder(metadata.thread_id, cx)) {
        Some(holder) if holder != client => bail!(
            "\"{}\" is being driven by {holder}. Ask the person to take it back in Zed, or wait for {holder} to release it.",
            metadata.display_title()
        ),
        _ => Ok(()),
    }
}

fn holds_claim(metadata: &ThreadMetadata, params: &Value, cx: &mut AsyncApp) -> bool {
    let client = client_of(params);
    cx.update(|cx| claims::holder(metadata.thread_id, cx))
        .as_deref()
        == Some(client.as_str())
}

fn check_text(text: &str, what: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        bail!("{what} must not be empty");
    }
    if text.len() > MAX_MESSAGE_CHARS {
        bail!("{what} is too long (at most {MAX_MESSAGE_CHARS} characters)");
    }
    Ok(text.to_string())
}

fn describe_folders(metadata: &ThreadMetadata) -> String {
    metadata
        .folder_paths()
        .paths()
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Deserialize)]
struct SendMessageParams {
    id: String,
    text: String,
}

pub async fn send_message(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: SendMessageParams = parse(raw.clone(), "send_message")?;
    let text = check_text(&params.text, "the message")?;
    let metadata = cx.update(|cx| find_thread_metadata(&params.id, cx))?;
    if metadata.is_draft() {
        bail!("this thread is a draft; use create_thread to start one");
    }

    ensure_not_driven_by_another(&metadata, &raw, cx)?;
    // A client that holds the claim was approved when it took the thread over,
    // so each message does not ask again.
    if holds_claim(&metadata, &raw, cx) {
        ensure_not_denied(Capability::SendMessage, cx).await?;
    } else {
        authorize(
            Capability::SendMessage,
            format!(
                "Send a message to \"{}\" ({}):\n\n{}",
                metadata.display_title(),
                describe_folders(&metadata),
                truncate_for_prompt(&text)
            ),
            cx,
        )
        .await?;
    }

    let (window, view) = open_thread_view(&metadata, cx).await?;
    window
        .update(cx, |_, window, cx| -> Result<()> {
            view.update(cx, |view, cx| {
                if view.thread.read(cx).status() != ThreadStatus::Idle {
                    bail!("the thread is busy; wait for it to finish or cancel it first");
                }
                let contents = vec![acp_v2::ContentBlock::from(text.as_str())];
                view.send_content(
                    Task::ready(Ok(Some((contents, Vec::new())))),
                    false,
                    window,
                    cx,
                );
                Ok(())
            })
        })
        .map_err(|_| anyhow!("the window closed"))??;
    // Each message keeps a claim alive.
    if holds_claim(&metadata, &raw, cx) {
        let client = client_of(&raw);
        cx.update(|cx| claims::claim(metadata.thread_id, &client, DEFAULT_CLAIM, cx))?;
    }
    Ok(json!({ "sent": true, "id": params.id }))
}

/// The view of a thread, opening the thread in its project's agent panel first
/// if it is not already open.
async fn open_thread_view(
    metadata: &ThreadMetadata,
    cx: &mut AsyncApp,
) -> Result<(
    WindowHandle<MultiWorkspace>,
    Entity<crate::conversation_view::ThreadView>,
)> {
    let thread_id = metadata.thread_id;
    if let Some(found) = cx.update(|cx| find_open_thread_view(thread_id, cx)) {
        return Ok(found);
    }

    let opened = cx.update(|cx| -> Result<()> {
        for window in cx.windows() {
            let Some(window) = window.downcast::<MultiWorkspace>() else {
                continue;
            };
            let Ok(multi_workspace) = window.read(cx) else {
                continue;
            };
            let Some(workspace) = multi_workspace.workspace_for_paths(
                metadata.folder_paths(),
                metadata.remote_connection.as_ref(),
                cx,
            ) else {
                continue;
            };
            let Some(panel) = workspace.read(cx).panel::<AgentPanel>(cx) else {
                continue;
            };
            let agent = Agent::from(metadata.agent_id.clone());
            window.update(cx, |_, window, cx| {
                panel.update(cx, |panel, cx| {
                    panel.load_agent_thread(
                        agent,
                        thread_id,
                        None,
                        None,
                        false,
                        AgentThreadSource::AgentPanel,
                        window,
                        cx,
                    );
                });
            })?;
            return Ok(());
        }
        bail!(
            "the thread's project ({}) is not open in Zed, so it cannot be opened",
            describe_folders(metadata)
        )
    });
    opened?;

    let started = std::time::Instant::now();
    loop {
        if let Some(found) = cx.update(|cx| find_open_thread_view(thread_id, cx)) {
            return Ok(found);
        }
        if started.elapsed() > OPEN_THREAD_TIMEOUT {
            bail!("the thread did not finish opening in time");
        }
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
    }
}

fn find_open_thread_view(
    thread_id: ThreadId,
    cx: &gpui::App,
) -> Option<(
    WindowHandle<MultiWorkspace>,
    Entity<crate::conversation_view::ThreadView>,
)> {
    live_conversation_views(cx)
        .into_iter()
        .find(|(_, view)| view.read(cx).thread_id == thread_id)
        .and_then(|(window, view)| Some((window, view.read(cx).root_thread_view()?)))
}

#[derive(Deserialize)]
struct CreateThreadParams {
    /// A folder that is open in Zed.
    project: String,
    text: String,
    /// The id of the agent to use; the Zed agent when left out.
    agent: Option<String>,
    /// The model to run on; the agent's default when left out.
    model: Option<String>,
}

pub async fn create_thread(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: CreateThreadParams = parse(raw.clone(), "create_thread")?;
    let client = client_of(&raw);
    let session = session_of(&raw);
    let text = check_text(&params.text, "the message")?;
    let project = std::path::PathBuf::from(&params.project);
    if !cx.update(|cx| Policy::current(cx).includes([project.as_path()])) {
        bail!(
            "{} is outside the projects thread control is limited to",
            params.project
        );
    }

    // Only Zed's own agent has its models known before a thread exists.
    if let Some(requested) = &params.model
        && params
            .agent
            .as_deref()
            .is_none_or(|agent| Agent::from(AgentId::new(agent.to_string())) == Agent::NativeAgent)
    {
        cx.update(|cx| model::resolve(requested, &model::native_choices(cx)))?;
    }
    let model_line = cx.update(|cx| describe_model(&params, cx));

    if session.is_some_and(|session| cx.update(|cx| claims::session_is_approved(session, cx))) {
        ensure_not_denied(Capability::CreateThread, cx).await?;
    } else {
        let approval = authorize_in_modal(
            Capability::CreateThread,
            ApprovalRequest {
                headline: "Another program wants to start a Zed thread",
                summary: format!(
                    "{client} wants to start a new thread in {}{}, with this first message. {model_line} Its agent starts working on it straight away.",
                    params.project,
                    params
                        .agent
                        .as_deref()
                        .map(|agent| format!(" with the agent \"{agent}\""))
                        .unwrap_or_default(),
                ),
                message: Some(text.clone()),
                client: client.clone(),
                offer_session: session.is_some(),
            },
            cx,
        )
        .await?;
        if let Some(session) = session
            && approval == Approval::ForSession
        {
            cx.update(|cx| claims::approve_session(session, cx));
        }
    }

    let agent = match params.agent {
        Some(agent) => Agent::from(AgentId::new(agent)),
        None => Agent::NativeAgent,
    };
    if let Some(requested) = &params.model {
        return create_thread_on_model(agent, &project, text, requested, &client, cx).await;
    }

    let thread_id = cx.update(|cx| -> Result<ThreadId> {
        let (window, panel) = panel_for_project(&project, cx)?;
        let blocks = vec![acp_v2::ContentBlock::from(text.as_str())];
        window.update(cx, |_, window, cx| {
            panel.update(cx, |panel, cx| {
                panel.start_thread_with_content(
                    agent.clone(),
                    AgentInitialContent::ContentBlock {
                        blocks,
                        auto_submit: true,
                    },
                    window,
                    cx,
                )
            })
        })?
    })?;
    Ok(json!({ "created": true, "id": thread_id.to_key_string() }))
}

/// The agent panel of the open project that has this folder.
fn panel_for_project(
    project: &std::path::Path,
    cx: &gpui::App,
) -> Result<(WindowHandle<MultiWorkspace>, Entity<AgentPanel>)> {
    for window in cx.windows() {
        let Some(window) = window.downcast::<MultiWorkspace>() else {
            continue;
        };
        let Ok(multi_workspace) = window.read(cx) else {
            continue;
        };
        let workspace = multi_workspace.workspaces().find(|workspace| {
            workspace
                .read(cx)
                .root_paths(cx)
                .iter()
                .any(|root| root.as_ref() == project)
        });
        if let Some(panel) =
            workspace.and_then(|workspace| workspace.read(cx).panel::<AgentPanel>(cx))
        {
            return Ok((window, panel));
        }
    }
    bail!("{} is not a project that is open in Zed", project.display())
}

/// What the approval prompt says about the model.
fn describe_model(params: &CreateThreadParams, cx: &gpui::App) -> String {
    let agent = params.agent.as_deref().map_or_else(
        || Agent::NativeAgent,
        |agent| Agent::from(AgentId::new(agent.to_string())),
    );
    let name = params.agent.as_deref().unwrap_or("Zed Agent");
    if let Some(model) = &params.model {
        return format!("Agent: {name}. Model: {model}.");
    }
    let default = if agent == Agent::NativeAgent {
        AgentSettings::get_global(cx)
            .default_model
            .as_ref()
            .map(|model| format!("{}/{}", model.provider.0, model.model))
    } else {
        AllAgentServersSettings::get_global(cx)
            .get(name)
            .and_then(|settings| settings.default_config_option("model"))
            .map(|value| value.to_string())
    };
    match default {
        Some(default) => format!("Agent: {name}. Model: its default, {default}."),
        None => format!("Agent: {name}. Model: its default (Zed does not know which)."),
    }
}

/// Starts a thread without a message, selects the model, and only then sends.
/// If the model cannot be selected the thread is removed and nothing is sent.
async fn create_thread_on_model(
    agent: Agent,
    project: &std::path::Path,
    text: String,
    requested: &str,
    client: &str,
    cx: &mut AsyncApp,
) -> Result<Value> {
    let (window, panel, thread_id) = cx.update(|cx| -> Result<_> {
        let (window, panel) = panel_for_project(project, cx)?;
        let thread_id = window.update(cx, |_, window, cx| {
            panel.update(cx, |panel, cx| {
                panel.create_thread_with_options(
                    CreateThreadOptions {
                        agent: Some(agent),
                        ..Default::default()
                    },
                    AgentThreadSource::AgentPanel,
                    window,
                    cx,
                )
            })
        })?;
        Ok((window, panel, thread_id))
    })?;

    let sent: Result<String> = async {
        let started = std::time::Instant::now();
        let (conversation, thread_view) = loop {
            let found = cx.update(|cx| {
                let (_, view) = live_conversation_views(cx)
                    .into_iter()
                    .find(|(_, view)| view.read(cx).thread_id == thread_id)?;
                let thread_view = view.read(cx).root_thread_view()?;
                Some((view, thread_view))
            });
            if let Some(found) = found {
                break found;
            }
            if started.elapsed() > OPEN_THREAD_TIMEOUT {
                bail!("the agent did not start in time");
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        };
        let chosen = model::apply(&conversation, requested, client, cx).await?;
        window.update(cx, |_, window, cx| {
            thread_view.update(cx, |view, cx| {
                let contents = vec![acp_v2::ContentBlock::from(text.as_str())];
                view.send_content(
                    Task::ready(Ok(Some((contents, Vec::new())))),
                    false,
                    window,
                    cx,
                );
            })
        })?;
        Ok(chosen)
    }
    .await;

    match sent {
        Ok(model) => {
            Ok(json!({ "created": true, "id": thread_id.to_key_string(), "model": model }))
        }
        Err(error) => {
            window.update(cx, |_, window, cx| {
                panel.update(cx, |panel, cx| {
                    panel.remove_thread_without_activating_draft(thread_id, window, cx)
                })
            })?;
            Err(error.context("no thread was started and nothing was sent"))
        }
    }
}

#[derive(Deserialize)]
struct SetModelParams {
    id: String,
    model: String,
}

pub async fn set_model(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: SetModelParams = parse(raw.clone(), "set_model")?;
    let metadata = cx.update(|cx| find_thread_metadata(&params.id, cx))?;
    ensure_not_driven_by_another(&metadata, &raw, cx)?;
    let view = cx.update(|cx| idle_view(metadata.thread_id, cx))?;
    let chosen = cx.update(|cx| model::resolve(&params.model, &model::choices(&view, cx)?))?;

    let client = client_of(&raw);
    if holds_claim(&metadata, &raw, cx) {
        ensure_not_denied(Capability::SetModel, cx).await?;
    } else {
        authorize(
            Capability::SetModel,
            format!(
                "{client} wants to change the model of \"{}\" to {}",
                metadata.display_title(),
                chosen.name
            ),
            cx,
        )
        .await?;
    }

    // It may have started running while you were deciding.
    let view = cx.update(|cx| idle_view(metadata.thread_id, cx))?;
    let model = model::apply(&view, &chosen.value, &client, cx).await?;
    if holds_claim(&metadata, &raw, cx) {
        cx.update(|cx| claims::claim(metadata.thread_id, &client, DEFAULT_CLAIM, cx))?;
    }
    Ok(json!({ "id": params.id, "model": model }))
}

fn idle_view(thread_id: ThreadId, cx: &gpui::App) -> Result<Entity<ConversationView>> {
    let view = live_conversation_views(cx)
        .into_iter()
        .map(|(_, view)| view)
        .find(|view| view.read(cx).thread_id == thread_id)
        .context("the thread is not open in Zed, so its model cannot be changed")?;
    let thread = view
        .read(cx)
        .root_thread(cx)
        .context("the thread is still opening")?;
    if thread.read(cx).status() != ThreadStatus::Idle {
        bail!("the thread is busy; wait for it to finish or cancel it first");
    }
    Ok(view)
}

#[derive(Deserialize)]
struct ThreadIdParams {
    id: String,
}

pub async fn cancel_turn(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: ThreadIdParams = parse(raw.clone(), "cancel_turn")?;
    let metadata = cx.update(|cx| find_thread_metadata(&params.id, cx))?;
    ensure_not_driven_by_another(&metadata, &raw, cx)?;
    let thread = cx
        .update(|cx| {
            live_conversation_views(cx)
                .into_iter()
                .find(|(_, view)| view.read(cx).thread_id == metadata.thread_id)
                .and_then(|(_, view)| view.read(cx).root_thread(cx))
        })
        .context("the thread is not open in Zed, so nothing is running in it")?;
    if cx.update(|cx| thread.read(cx).status()) == ThreadStatus::Idle {
        bail!("nothing is running in this thread");
    }

    if holds_claim(&metadata, &raw, cx) {
        ensure_not_denied(Capability::CancelTurn, cx).await?;
    } else {
        authorize(
            Capability::CancelTurn,
            format!("Stop the agent running in \"{}\"", metadata.display_title()),
            cx,
        )
        .await?;
    }

    let cancel_task = thread.update(cx, |thread, cx| thread.cancel(cx));
    cancel_task.await.context("the agent did not stop")?;
    Ok(json!({ "cancelled": true, "id": params.id }))
}

#[derive(Deserialize)]
struct ArchiveThreadParams {
    id: String,
    /// `false` restores the thread.
    #[serde(default = "archive_by_default")]
    archived: bool,
}

fn archive_by_default() -> bool {
    true
}

pub async fn archive_thread(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: ArchiveThreadParams = parse(raw.clone(), "archive_thread")?;
    let metadata = cx.update(|cx| find_thread_metadata(&params.id, cx))?;
    ensure_not_driven_by_another(&metadata, &raw, cx)?;

    authorize(
        Capability::ArchiveThread,
        format!(
            "{} the thread \"{}\"",
            if params.archived {
                "Archive"
            } else {
                "Restore"
            },
            metadata.display_title()
        ),
        cx,
    )
    .await?;

    cx.update(|cx| {
        ThreadMetadataStore::global(cx).update(cx, |store, cx| {
            if params.archived {
                store.archive(metadata.thread_id, None, cx);
            } else {
                store.unarchive(metadata.thread_id, cx);
            }
        });
    });
    Ok(json!({ "id": params.id, "archived": params.archived }))
}

#[derive(Deserialize)]
struct RenameThreadParams {
    id: String,
    title: String,
}

pub async fn rename_thread(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: RenameThreadParams = parse(raw.clone(), "rename_thread")?;
    let title = check_text(&params.title, "the title")?;
    if title.len() > 200 || title.contains('\n') {
        bail!("the title must be one line of at most 200 characters");
    }
    let metadata = cx.update(|cx| find_thread_metadata(&params.id, cx))?;
    ensure_not_driven_by_another(&metadata, &raw, cx)?;

    authorize(
        Capability::RenameThread,
        format!("Rename \"{}\" to \"{title}\"", metadata.display_title()),
        cx,
    )
    .await?;

    cx.update(|cx| {
        ThreadMetadataStore::global(cx).update(cx, |store, cx| {
            store.set_title_override(metadata.thread_id, title.clone().into(), cx);
        });
    });
    Ok(json!({ "id": params.id, "title": title }))
}

#[derive(Deserialize)]
struct ClaimThreadParams {
    id: String,
    /// How long the claim lasts without another message; 10 by default.
    minutes: Option<u64>,
}

pub async fn claim_thread(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: ClaimThreadParams = parse(raw.clone(), "claim_thread")?;
    let client = client_of(&raw);
    let duration = params
        .minutes
        .map(|minutes| Duration::from_secs(minutes.clamp(1, MAX_CLAIM.as_secs() / 60) * 60))
        .unwrap_or(DEFAULT_CLAIM);
    let metadata = cx.update(|cx| find_thread_metadata(&params.id, cx))?;
    if metadata.is_draft() {
        bail!("this thread is a draft; use create_thread to start one");
    }
    ensure_not_driven_by_another(&metadata, &raw, cx)?;

    let session = session_of(&raw);
    let session_approved = session.is_some_and(|session| {
        cx.update(|cx| claims::session_may_claim(session, metadata.thread_id, cx))
    });
    if holds_claim(&metadata, &raw, cx) || session_approved {
        ensure_not_denied(Capability::ClaimThread, cx).await?;
    } else {
        let approval = authorize_in_modal(
            Capability::ClaimThread,
            ApprovalRequest {
                headline: "Another program wants to take over a Zed thread",
                summary: format!(
                    "{client} wants to take over \"{}\" ({}). It will be the one sending this thread messages, and the thread's own message box is locked until it hands the thread back, you take it back, or {} minutes pass.",
                    metadata.display_title(),
                    describe_folders(&metadata),
                    duration.as_secs() / 60
                ),
                message: None,
                client: client.clone(),
                offer_session: session.is_some(),
            },
            cx,
        )
        .await?;
        if let Some(session) = session {
            cx.update(|cx| {
                if approval == Approval::ForSession {
                    claims::approve_session(session, cx);
                }
                claims::allow_thread_again(session, metadata.thread_id, cx);
            });
        }
    }

    // Open it first, so the lock and the banner show where you are looking.
    open_thread_view(&metadata, cx).await?;
    cx.update(|cx| claims::claim(metadata.thread_id, &client, duration, cx))?;

    // Where the thread stands, so the program can carry on from here.
    let handoff = super::handoff_json(&params.id, None, cx).await;
    let mut result = json!({
        "claimed": true,
        "id": params.id,
        "minutes": duration.as_secs() / 60,
        "note": "Each message you send keeps the claim alive. Call release_thread, with a note on what you did and what is left, when you are done.",
    });
    match handoff {
        Ok(handoff) => result["handoff"] = handoff,
        Err(error) => result["handoff_error"] = json!(format!("{error:#}")),
    }
    Ok(result)
}

#[derive(Deserialize)]
struct ReleaseThreadParams {
    id: String,
    /// What was done and what is left. Put in the thread's message box for the
    /// person to read and send; nothing is sent.
    note: Option<String>,
}

const MAX_NOTE_CHARS: usize = 5_000;

pub async fn release_thread(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: ReleaseThreadParams = parse(raw.clone(), "release_thread")?;
    let client = client_of(&raw);
    let note = match params.note.as_deref().map(str::trim) {
        Some("") | None => None,
        Some(note) if note.len() > MAX_NOTE_CHARS => {
            bail!("the note is too long (at most {MAX_NOTE_CHARS} characters)")
        }
        Some(note) => Some(note.to_string()),
    };
    let metadata = cx.update(|cx| find_thread_metadata(&params.id, cx))?;
    let released = cx.update(|cx| claims::release(metadata.thread_id, Some(&client), cx));

    // The note goes in the message box, unsent, so the person decides when the
    // thread's own agent hears about it. It is only for a program that held the claim.
    let mut left_note = false;
    if released && let Some(note) = note {
        if let Some((window, view)) = cx.update(|cx| find_open_thread_view(metadata.thread_id, cx))
        {
            let text = format!("Handover from {client}:\n{note}");
            left_note = window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.message_editor.update(cx, |editor, cx| {
                            let existing = editor.text(cx);
                            let combined = if existing.trim().is_empty() {
                                text
                            } else {
                                format!("{}\n\n{text}", existing.trim_end())
                            };
                            // `MessageEditor::set_text` only exists with `test-support`.
                            editor.editor().update(cx, |editor, cx| {
                                editor.set_text(combined, window, cx);
                            });
                        });
                    });
                })
                .is_ok();
        }
    }
    Ok(json!({
        "released": released,
        "id": params.id,
        "note_left_in_message_box": left_note,
    }))
}
