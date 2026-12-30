//! The things the control server can do to threads. Every one checks its
//! permission first, and an `ask` permission waits for you in Zed.

use super::approval::ApprovalRequest;
use super::claims::{self, DEFAULT_CLAIM, MAX_CLAIM};
use super::model;
use super::policy::{
    Approval, Capability, Policy, authorize, authorize_in_modal, ensure_not_denied,
};
use super::{
    find_thread_metadata, host_name, live_conversation_views, truncate_for_prompt, unsaved_thread,
};
use crate::DEFAULT_THREAD_TITLE;
use crate::agent_panel::CreateThreadOptions;
use crate::conversation_view::ConversationView;
use crate::scheduled_runs::{Outcome, Unattended};
use crate::thread_metadata_store::{ThreadId, ThreadMetadata, ThreadMetadataStore};
use crate::unicode_confusables::{is_bidi_control, is_invisible};
use crate::{Agent, AgentInitialContent, AgentPanel, AgentThreadSource};
use acp_thread::ThreadStatus;
use agent_client_protocol::v2::schema as acp_v2;
use agent_settings::AgentSettings;
use anyhow::{Context as _, Result, anyhow, bail};
use fs::Fs;
use gpui::{App, AsyncApp, Entity, Global, Task, WeakEntity, WindowHandle};
use project::{AgentId, agent_server_store::AllAgentServersSettings};
use remote::{ConnectionState, RemoteConnectionOptions};
use serde::Deserialize;
use serde_json::{Value, json};
use settings::Settings as _;
use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
    sync::Arc,
    time::Duration,
};
use util::truncate_and_trailoff;
use workspace::{MultiWorkspace, OpenMode, Workspace};

const MAX_MESSAGE_CHARS: usize = 100_000;
const OPEN_THREAD_TIMEOUT: Duration = Duration::from_secs(20);
/// How many tenths of a second `create_thread` waits for a new thread to be saved.
const SAVE_THREAD_POLLS: usize = 100;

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
    cx.update(|cx| a2ui_preview::message_sent(&metadata.thread_id.to_key_string(), cx));
    // Each message keeps a claim alive.
    if holds_claim(&metadata, &raw, cx) {
        let client = client_of(&raw);
        cx.update(|cx| claims::claim(metadata.thread_id, &client, DEFAULT_CLAIM, cx))?;
    }
    Ok(json!({ "sent": true, "id": params.id }))
}

/// Sends a waiting resume or a scheduled message, unless the thread has been
/// archived or is in no state to take it.
pub(crate) async fn send_to_thread(
    thread_id: ThreadId,
    unattended: Unattended,
    cx: &mut AsyncApp,
) -> Result<Outcome> {
    let metadata = cx.update(|cx| {
        ThreadMetadataStore::try_global(cx)
            .and_then(|store| store.read(cx).entry(thread_id).cloned())
    });
    let Some(metadata) = metadata.filter(|metadata| !metadata.archived && !metadata.is_draft())
    else {
        return Ok(Outcome::Gone);
    };
    if cx.update(|cx| claims::holder(thread_id, cx)).is_some() {
        return Ok(Outcome::Busy);
    }
    let (window, view) = open_thread_view(&metadata, cx).await?;
    window.update(cx, |_, window, cx| {
        view.update(cx, |view, cx| view.send_unattended(unattended, window, cx))
    })
}

/// Held while a thread is being opened, so two calls at once cannot load its project twice.
#[derive(Default)]
struct OpeningThread(Arc<futures::lock::Mutex<()>>);

impl Global for OpeningThread {}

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
    let lock = cx.update(|cx| cx.default_global::<OpeningThread>().0.clone());
    let _opening = lock.lock().await;
    if let Some(found) = cx.update(|cx| find_open_thread_view(thread_id, cx)) {
        return Ok(found);
    }

    let (window, workspace) = workspace_for_thread(metadata, cx).await?;
    // A workspace that was only just loaded gets its panels a little later.
    let started = std::time::Instant::now();
    let panel = loop {
        if let Some(panel) = cx.update(|cx| workspace.read(cx).panel::<AgentPanel>(cx)) {
            break panel;
        }
        if started.elapsed() > OPEN_THREAD_TIMEOUT {
            bail!(
                "Zed has no agent panel for {}; open that project in Zed and try again",
                describe_folders(metadata)
            );
        }
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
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

/// The workspace for a thread's folders. After a restart Zed loads only the active project of each
/// window, so a project listed in the sidebar may have to be loaded here, in the background.
async fn workspace_for_thread(
    metadata: &ThreadMetadata,
    cx: &mut AsyncApp,
) -> Result<(WindowHandle<MultiWorkspace>, Entity<Workspace>)> {
    let paths = metadata.folder_paths();
    let host = metadata.remote_connection.as_ref();
    let main_paths = metadata.worktree_paths.main_worktree_path_list();
    let (loaded, listed) = cx.update(|cx| {
        let mut listed = None;
        for window in cx.windows() {
            let Some(window) = window.downcast::<MultiWorkspace>() else {
                continue;
            };
            let Ok(multi_workspace) = window.read(cx) else {
                continue;
            };
            if let Some(workspace) = multi_workspace.workspace_for_paths(paths, host, cx) {
                return (Some((window, workspace)), None);
            }
            if multi_workspace
                .project_groups(cx)
                .iter()
                .any(|group| group.key.host() == host && group.key.path_list() == main_paths)
            {
                listed.get_or_insert(window);
            }
        }
        (None, listed)
    });
    if let Some(found) = loaded {
        return Ok(found);
    }
    let Some(window) = listed else {
        bail!(
            "the thread's project ({}) is not open in Zed. Open it in Zed, then try again",
            describe_folders(metadata)
        );
    };
    if host.is_some() {
        bail!(
            "the thread's project ({}) is not open in Zed: it is on {} and is not connected. Open it from the threads sidebar, then try again",
            describe_folders(metadata),
            host_name(host)
        );
    }
    // Loading a project starts its language servers, so here every folder must be in reach.
    if !cx.update(|cx| {
        let policy = Policy::current(cx);
        paths
            .paths()
            .iter()
            .all(|path| policy.includes([path.as_path()]))
    }) {
        bail!(
            "the thread's project ({}) is partly outside the projects thread control is limited to. Open it in Zed, then try again",
            describe_folders(metadata)
        );
    }
    // Opening a folder that has been deleted, such as a removed git worktree, would show an empty project.
    let fs = cx.update(|cx| <dyn Fs>::global(cx));
    for path in paths.paths() {
        let found = fs
            .metadata(path)
            .await
            .with_context(|| format!("could not read the folder {}", path.display()))?;
        if found.is_none() {
            bail!("the thread's folder {} no longer exists", path.display());
        }
    }
    let workspace = window
        .update(cx, |multi_workspace, window, cx| {
            multi_workspace.find_or_create_local_workspace(
                paths.clone(),
                None,
                None,
                OpenMode::Add,
                None,
                window,
                cx,
            )
        })?
        .await?;
    Ok((window, workspace))
}

pub(super) fn find_open_thread_view(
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
    /// The machine the project is on, as named by `list_projects`. Needed only
    /// when the same folder is open on more than one.
    host: Option<String>,
    /// The id of the agent to use; the Zed agent when left out.
    agent: Option<String>,
    /// The model to run on; the agent's default when left out.
    model: Option<String>,
}

/// A workspace with the project open, and the machine it is on. `panel` is
/// `None` when the workspace has no agent panel.
struct OpenWorkspace {
    host: Option<RemoteConnectionOptions>,
    window: WindowHandle<MultiWorkspace>,
    workspace: WeakEntity<Workspace>,
    panel: Option<WeakEntity<AgentPanel>>,
}

fn open_workspaces(project: &Path, cx: &App) -> Vec<OpenWorkspace> {
    let mut open = Vec::new();
    for window in cx.windows() {
        let Some(window) = window.downcast::<MultiWorkspace>() else {
            continue;
        };
        let Ok(multi_workspace) = window.read(cx) else {
            continue;
        };
        for entity in multi_workspace.workspaces() {
            let workspace = entity.read(cx);
            if !workspace
                .root_paths(cx)
                .iter()
                .any(|root| root.as_ref() == project)
            {
                continue;
            }
            let host = workspace
                .project()
                .read(cx)
                .remote_connection_options(cx)
                .cloned();
            open.push(OpenWorkspace {
                host,
                window,
                workspace: entity.downgrade(),
                panel: workspace
                    .panel::<AgentPanel>(cx)
                    .map(|panel| panel.downgrade()),
            });
        }
    }
    open
}

/// Picks which of the machines `project` is open on to use, refusing to guess
/// between different ones.
fn choose_host<T>(
    project: &str,
    wanted: Option<&str>,
    mut open: Vec<T>,
    host_of: impl Fn(&T) -> Option<&RemoteConnectionOptions>,
) -> Result<T> {
    let names = || {
        open.iter()
            .map(|entry| host_name(host_of(entry)))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut matches = open
        .iter()
        .enumerate()
        .filter(|(_, entry)| wanted.is_none_or(|wanted| host_name(host_of(entry)) == wanted));
    let Some((index, first)) = matches.next() else {
        match wanted {
            Some(wanted) if !open.is_empty() => bail!(
                "{project} is not open in Zed on {wanted}. It is open on: {}",
                names()
            ),
            Some(wanted) => bail!("{project} is not a project that is open in Zed on {wanted}"),
            None => bail!("{project} is not a project that is open in Zed"),
        }
    };
    let identity = host_of(first).map(|host| host.identity());
    if matches.any(|(_, entry)| host_of(entry).map(|host| host.identity()) != identity) {
        match wanted {
            Some(wanted) => bail!(
                "{project} is open on more than one machine called {wanted}. Give the connections different nicknames in Zed's settings"
            ),
            None => bail!(
                "{project} is open on more than one machine. Pass host to say which: {}",
                names()
            ),
        }
    }
    Ok(open.swap_remove(index))
}

/// The panel chosen before asking, if its workspace still has the folder on the
/// machine the person was shown. It never looks for another one.
fn still_open(chosen: &OpenWorkspace, project: &Path, cx: &App) -> Result<Entity<AgentPanel>> {
    let panel = chosen.window.read(cx).ok().and_then(|multi_workspace| {
        let workspace = multi_workspace
            .workspaces()
            .find(|workspace| workspace.entity_id() == chosen.workspace.entity_id())?
            .read(cx);
        let remote = workspace.project().read(cx);
        let unchanged = workspace
            .root_paths(cx)
            .iter()
            .any(|root| root.as_ref() == project)
            && remote.remote_connection_identity(cx)
                == chosen.host.as_ref().map(|host| host.identity())
            && remote
                .remote_connection_state(cx)
                .is_none_or(|state| state == ConnectionState::Connected);
        unchanged
            .then(|| chosen.panel.as_ref()?.upgrade())
            .flatten()
    });
    panel.with_context(|| {
        format!(
            "{} is no longer open and connected on {}, so no thread was started",
            project.display(),
            host_name(chosen.host.as_ref())
        )
    })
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

    ensure_not_denied(Capability::CreateThread, cx).await?;
    // Chosen before asking, so the thread starts on the machine the person approved.
    let open = cx.update(|cx| open_workspaces(&project, cx));
    let chosen = choose_host(&params.project, params.host.as_deref(), open, |open| {
        open.host.as_ref()
    })?;
    let machine = host_name(chosen.host.as_ref());
    if chosen.panel.is_none() {
        bail!(
            "{} is open on {machine}, but Zed has no agent panel for it there",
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

    if !session.is_some_and(|session| cx.update(|cx| claims::session_is_approved(session, cx))) {
        let approval = authorize_in_modal(
            Capability::CreateThread,
            ApprovalRequest {
                headline: "Another program wants to start a Zed thread",
                summary: format!(
                    "{client} wants to start a new thread in {} on {machine}{}, with this first message. {model_line} Its agent starts working on it straight away.",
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
        return create_thread_on_model(agent, &chosen, &project, text, requested, &client, cx)
            .await;
    }

    let panel = cx.update(|cx| still_open(&chosen, &project, cx))?;
    let blocks = vec![acp_v2::ContentBlock::from(text.as_str())];
    let thread_id = chosen.window.update(cx, |_, window, cx| {
        panel.update(cx, |panel, cx| {
            panel.start_thread_with_content(
                agent,
                AgentInitialContent::ContentBlock {
                    blocks,
                    auto_submit: true,
                },
                window,
                cx,
            )
        })
    })??;
    let id = thread_id.to_key_string();
    cx.update(|cx| a2ui_preview::message_sent(&id, cx));
    for _ in 0..SAVE_THREAD_POLLS {
        match cx.update(|cx| unsaved_thread(&id, cx)) {
            Some(thread) if thread["status"] == "starting" => {}
            _ => break,
        }
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
    }
    let mut result = json!({ "created": true, "id": id });
    if let Some(thread) = cx.update(|cx| unsaved_thread(&id, cx)) {
        result["status"] = thread["status"].clone();
        result["message"] = thread["message"].clone();
    }
    Ok(result)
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
    chosen: &OpenWorkspace,
    project: &Path,
    text: String,
    requested: &str,
    client: &str,
    cx: &mut AsyncApp,
) -> Result<Value> {
    let window = chosen.window;
    let (panel, thread_id) = cx.update(|cx| -> Result<_> {
        let panel = still_open(chosen, project, cx)?;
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
        Ok((panel, thread_id))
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
        let model = model::apply(&conversation, requested, client, cx).await?;
        cx.update(|cx| still_open(chosen, project, cx))?;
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
        Ok(model)
    }
    .await;

    match sent {
        Ok(model) => {
            cx.update(|cx| a2ui_preview::message_sent(&thread_id.to_key_string(), cx));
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
    id: Option<String>,
    ids: Option<Vec<String>>,
    /// `false` restores the thread.
    #[serde(default = "archive_by_default")]
    archived: bool,
}

fn archive_by_default() -> bool {
    true
}

const MAX_ARCHIVE_GROUP: usize = 100;
const MAX_NAMED_THREADS: usize = 20;
const MAX_NAMED_TITLE_CHARS: usize = 80;

/// A title as one short, plain line, so that it cannot pose as other lines of
/// the question or reorder what is around it. Separators become spaces so words
/// stay apart; hidden characters are dropped so they cannot split or disguise one.
fn title_for_list(title: &str) -> String {
    let plain: String = title
        .chars()
        .map(|character| {
            if character.is_whitespace() || character.is_control() {
                ' '
            } else {
                character
            }
        })
        .filter(|&character| !is_bidi_control(character) && !is_invisible(character))
        .collect();
    let words = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.is_empty() {
        return DEFAULT_THREAD_TITLE.to_string();
    }
    truncate_and_trailoff(&words, MAX_NAMED_TITLE_CHARS)
}

fn thread_to_archive(id: &str, params: &Value, cx: &mut AsyncApp) -> Result<ThreadMetadata> {
    let metadata = cx.update(|cx| find_thread_metadata(id, cx))?;
    ensure_not_driven_by_another(&metadata, params, cx)?;
    Ok(metadata)
}

/// What the person is asked before a group is archived or restored.
fn describe_group(verb: &str, titles: &[String]) -> String {
    let noun = if titles.len() == 1 {
        "thread"
    } else {
        "threads"
    };
    let mut summary = format!("{verb} {} {noun}:", titles.len());
    for title in titles.iter().take(MAX_NAMED_THREADS) {
        summary.push_str(&format!("\n• {}", title_for_list(title)));
    }
    let unnamed = titles.len().saturating_sub(MAX_NAMED_THREADS);
    if unnamed > 0 {
        summary.push_str(&format!("\nand {unnamed} more"));
    }
    summary
}

pub async fn archive_thread(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: ArchiveThreadParams = parse(raw.clone(), "archive_thread")?;
    let (single, mut ids) = match (params.id, params.ids) {
        (Some(id), None) => (true, vec![id]),
        (None, Some(ids)) => (false, ids),
        (Some(_), Some(_)) => bail!("give `id` or `ids`, not both"),
        (None, None) => bail!("give `id` or `ids`"),
    };
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(id.clone()));
    if ids.is_empty() {
        bail!("`ids` must not be empty");
    }
    if ids.len() > MAX_ARCHIVE_GROUP {
        bail!("at most {MAX_ARCHIVE_GROUP} threads at a time");
    }

    let mut checked: Vec<_> = ids
        .into_iter()
        .map(|id| {
            let thread = thread_to_archive(&id, &raw, cx);
            (id, thread)
        })
        .collect();
    let titles: Vec<String> = checked
        .iter()
        .filter_map(|(_, thread)| thread.as_ref().ok())
        .map(|metadata| metadata.display_title().to_string())
        .collect();
    let verb = if params.archived {
        "Archive"
    } else {
        "Restore"
    };
    // With no thread that may change there is nothing to ask about.
    if let Some(title) = titles.first() {
        let summary = if single {
            format!("{verb} the thread \"{title}\"")
        } else {
            describe_group(verb, &titles)
        };
        authorize(Capability::ArchiveThread, summary, cx).await?;
    }

    // Another agent may have taken a thread over while you were deciding.
    for (id, thread) in &mut checked {
        if thread.is_ok() {
            *thread = thread_to_archive(id, &raw, cx);
        }
    }
    cx.update(|cx| {
        ThreadMetadataStore::global(cx).update(cx, |store, cx| {
            for metadata in checked
                .iter()
                .filter_map(|(_, thread)| thread.as_ref().ok())
            {
                if params.archived {
                    store.archive(metadata.thread_id, None, cx);
                } else {
                    store.unarchive(metadata.thread_id, cx);
                }
            }
        });
    });

    if single {
        let (id, thread) = checked.pop().context("no thread was given")?;
        thread?;
        return Ok(json!({ "id": id, "archived": params.archived }));
    }
    let failed = checked.iter().filter(|(_, thread)| thread.is_err()).count();
    let results: Vec<Value> = checked
        .into_iter()
        .map(|(id, thread)| match thread {
            Ok(_) => json!({ "id": id, "done": true }),
            Err(error) => json!({ "id": id, "done": false, "error": format!("{error:#}") }),
        })
        .collect();
    Ok(json!({ "archived": params.archived, "failed": failed, "results": results }))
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};
    use remote::SshConnectionOptions;
    use std::sync::Arc;

    fn ssh(host: &str, nickname: Option<&str>) -> Option<RemoteConnectionOptions> {
        Some(RemoteConnectionOptions::Ssh(SshConnectionOptions {
            host: host.into(),
            nickname: nickname.map(str::to_string),
            ..Default::default()
        }))
    }

    #[test]
    fn test_choose_host_never_guesses_between_machines() {
        let choose = |wanted, hosts: Vec<Option<RemoteConnectionOptions>>| {
            choose_host("/code/zed", wanted, hosts, |host| host.as_ref())
                .map(|host| host_name(host.as_ref()))
                .map_err(|error| error.to_string())
        };
        let both = || vec![None, ssh("studio", None)];
        assert_eq!(choose(Some("local"), both()), Ok("local".to_string()));
        assert_eq!(choose(Some("studio"), both()), Ok("studio".to_string()));
        let error = choose(None, both()).unwrap_err();
        assert!(error.contains("local, studio"), "{error}");
        let error = choose(Some("laptop"), both()).unwrap_err();
        assert!(error.contains("open on: local, studio"), "{error}");

        assert_eq!(
            choose(None, vec![ssh("studio", None)]),
            Ok("studio".to_string())
        );
        assert_eq!(
            choose(None, vec![None, None]),
            Ok("local".to_string()),
            "two windows, one machine"
        );
        assert!(choose(None, vec![]).is_err());

        let same_name = || vec![ssh("10.0.0.1", Some("mac")), ssh("10.0.0.2", Some("mac"))];
        let error = choose(Some("mac"), same_name()).unwrap_err();
        assert!(error.contains("nicknames"), "{error}");
    }

    /// Opens `root` in a window of its own, with an agent panel when `panel`.
    async fn open_window(
        fs: &Arc<fs::FakeFs>,
        root: &str,
        panel: bool,
        cx: &mut TestAppContext,
    ) -> WindowHandle<MultiWorkspace> {
        let project = project::Project::test(fs.clone(), [Path::new(root)], cx).await;
        let window = cx.add_window(|window, cx| MultiWorkspace::test_new(project, window, cx));
        if panel {
            cx.update(|cx| {
                agent::ThreadStore::init_global(cx);
                ThreadMetadataStore::init_global(cx);
                language_model::LanguageModelRegistry::test(cx);
            });
            window
                .update(cx, |multi_workspace, window, cx| {
                    let workspace = multi_workspace.workspace().clone();
                    workspace.update(cx, |workspace, cx| {
                        let panel = cx.new(|cx| AgentPanel::new(workspace, window, cx));
                        workspace.add_panel(panel, window, cx);
                    });
                })
                .unwrap();
        }
        window
    }

    #[gpui::test]
    async fn test_open_workspaces_keeps_a_window_without_an_agent_panel(cx: &mut TestAppContext) {
        crate::test_support::init_test(cx);
        let fs = fs::FakeFs::new(cx.executor());
        fs.insert_tree("/code/zed", json!({})).await;
        open_window(&fs, "/code/zed", true, cx).await;
        open_window(&fs, "/code/zed", false, cx).await;

        let open = cx.update(|cx| open_workspaces(Path::new("/code/zed"), cx));
        assert_eq!(
            open.len(),
            2,
            "the window without a panel still has the folder"
        );
        assert_eq!(open.iter().filter(|open| open.panel.is_some()).count(), 1);
    }

    #[gpui::test]
    async fn test_open_workspaces_finds_only_the_asked_for_folder(cx: &mut TestAppContext) {
        crate::test_support::init_test(cx);
        let fs = fs::FakeFs::new(cx.executor());
        fs.insert_tree("/code/zed", json!({})).await;
        fs.insert_tree("/code/other", json!({})).await;
        open_window(&fs, "/code/zed", true, cx).await;
        open_window(&fs, "/code/other", true, cx).await;

        let open = cx.update(|cx| open_workspaces(Path::new("/code/zed"), cx));
        assert_eq!(open.len(), 1, "the other folder is not the one asked for");
        assert!(open[0].panel.is_some());
        let chosen = choose_host("/code/zed", None, open, |open| open.host.as_ref());
        assert!(chosen.is_ok(), "one machine needs no host");

        let open = cx.update(|cx| open_workspaces(Path::new("/code/zed"), cx));
        let error = choose_host("/code/zed", Some("laptop"), open, |open| open.host.as_ref())
            .err()
            .expect("no open window is on a host called laptop");
        assert!(
            error.to_string().contains("not open in Zed on laptop"),
            "{error}"
        );
    }
}
