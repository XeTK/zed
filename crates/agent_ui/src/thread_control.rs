//! A local control server that lets other programs, such as an MCP bridge,
//! read the agent threads in this Zed and, if allowed, change them.
//!
//! It is off unless `agent.thread_control` says otherwise. Anything that changes
//! a thread needs `read_write` and then its own permission (`policy`). When on, it listens
//! on a Unix socket that only this user can use, and every request must carry
//! the token written to `control.json` in the data directory. Requests and
//! responses are single lines of JSON:
//!
//! ```text
//! {"token": "...", "method": "list_threads", "params": {"limit": 10}}
//! {"ok": true, "result": {...}}   or   {"ok": false, "error": "..."}
//! ```

pub(crate) mod actions;
pub(crate) use actions::send_to_thread;
pub(crate) mod approval;
pub(crate) mod claims;
mod handoff;
pub(crate) mod model;
pub(crate) mod policy;
mod preview;
mod prompts;

use crate::AgentPanel;
use crate::conversation_view::ConversationView;
use crate::thread_lineage::ThreadLineage;
use crate::thread_metadata_store::{ThreadId, ThreadMetadata, ThreadMetadataStore};
use acp_thread::claude_usage::{ClaudeUsage, UsageWindow};
use acp_thread::{
    AcpThread, AgentThreadEntry, MentionUri, SessionCost, ThreadStatus, ToolCallStatus,
};
use agent::ThreadStore;
use agent_client_protocol::v2::schema as acp;
use agent_settings::AgentSettings;
use anyhow::{Context as _, Result, anyhow};
use chrono::{DateTime, Utc};
use futures::{
    AsyncBufReadExt as _, AsyncWriteExt as _, FutureExt as _, StreamExt as _,
    future::{Either, Shared},
    io::BufReader,
};
use gpui::{App, AsyncApp, Entity, Global, SharedString, Task};
use net::async_net::{UnixListener, UnixStream};
use policy::Policy;
use remote::RemoteConnectionOptions;
use serde::Deserialize;
use serde_json::{Value, json};
use settings::{Settings as _, ThreadControlMode};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
};
use workspace::{MultiWorkspace, Workspace};

const DEFAULT_THREAD_LIMIT: usize = 50;
const MAX_THREAD_LIMIT: usize = 500;
const DEFAULT_ENTRY_LIMIT: usize = 50;
const MAX_ENTRY_LIMIT: usize = 500;
const MAX_ENTRY_CHARS: usize = 20_000;
const MAX_REQUEST_BYTES: u64 = 1024 * 1024;
/// How long a request that may need your answer waits before telling the caller
/// to call again. Shorter than the bridge's 60-second read timeout.
pub(crate) const WAIT_FOR_ANSWER: std::time::Duration = std::time::Duration::from_secs(45);
/// How long an answer nobody called back for is kept.
const KEEP_UNCOLLECTED_ANSWER: std::time::Duration = std::time::Duration::from_secs(10 * 60);

pub fn init(cx: &mut App) {
    preview::init(cx);
    claims::init(cx);
    cx.set_global(ControlServer::default());
    apply_settings(cx);
    cx.observe_global::<settings::SettingsStore>(apply_settings)
        .detach();
}

#[derive(Default)]
struct ControlServer {
    running: Option<RunningServer>,
    /// Where to put the socket and the discovery file, instead of the usual
    /// places. For tests, which must not touch the real ones.
    paths: Option<(PathBuf, PathBuf)>,
}

impl Global for ControlServer {}

struct RunningServer {
    mode: ThreadControlMode,
    socket_path: PathBuf,
    discovery_path: PathBuf,
    _accept_task: Task<()>,
    _watch_task: Task<()>,
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        std::fs::remove_file(&self.socket_path).ok();
        std::fs::remove_file(&self.discovery_path).ok();
    }
}

fn apply_settings(cx: &mut App) {
    let mode = AgentSettings::get_global(cx).thread_control;
    let running_mode = cx
        .global::<ControlServer>()
        .running
        .as_ref()
        .map(|r| r.mode);
    if running_mode == Some(mode) || (running_mode.is_none() && mode == ThreadControlMode::Off) {
        return;
    }

    // Dropping the old server closes its socket and removes its files.
    cx.global_mut::<ControlServer>().running = None;
    if mode == ThreadControlMode::Off {
        return;
    }

    let (socket, discovery) = cx
        .global::<ControlServer>()
        .paths
        .clone()
        .unwrap_or_else(|| (socket_path(), discovery_path()));
    match start_server(mode, socket, discovery, cx) {
        Ok(server) => cx.global_mut::<ControlServer>().running = Some(server),
        Err(error) => log::error!("failed to start the thread control server: {error:#}"),
    }
}

fn start_server(
    mode: ThreadControlMode,
    socket_path: PathBuf,
    discovery_path: PathBuf,
    cx: &mut App,
) -> Result<RunningServer> {
    std::fs::remove_file(&socket_path).ok();
    let listener = UnixListener::bind(&socket_path)
        .with_context(|| format!("binding {}", socket_path.display()))?;
    restrict_to_owner(&socket_path)?;

    let token = uuid::Uuid::new_v4().simple().to_string();
    write_discovery_file(&discovery_path, &socket_path, &token)?;

    let watch_task = cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            cx.update(prompts::observe);
        }
    });

    let accept_task = cx.spawn(async move |cx| {
        let mut incoming = listener.incoming();
        while let Some(stream) = incoming.next().await {
            let Ok(stream) = stream else {
                continue;
            };
            let token = token.clone();
            cx.spawn(async move |cx| {
                if let Err(error) = serve_connection(stream, &token, cx).await {
                    log::debug!("thread control connection ended: {error:#}");
                }
            })
            .detach();
        }
    });

    Ok(RunningServer {
        mode,
        socket_path,
        discovery_path,
        _accept_task: accept_task,
        _watch_task: watch_task,
    })
}

/// A short path: Unix socket paths longer than about 100 bytes cannot bind.
fn socket_path() -> PathBuf {
    PathBuf::from("/tmp").join(format!("zed-control-{}.sock", std::process::id()))
}

/// How a client finds the running server and the token to use.
pub fn discovery_path() -> PathBuf {
    paths::data_dir().join("control.json")
}

fn write_discovery_file(
    path: &std::path::Path,
    socket: &std::path::Path,
    token: &str,
) -> Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let contents = json!({
        "socket": socket,
        "token": token,
        "pid": std::process::id(),
    });
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("writing {}", path.display()))?;
    file.write_all(contents.to_string().as_bytes())?;
    Ok(())
}

fn restrict_to_owner(path: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("restricting {}", path.display()))
}

#[derive(Deserialize)]
struct Request {
    token: String,
    /// Which program is asking, as it named itself.
    #[serde(default)]
    client: Option<String>,
    /// A random id the bridge picks when it starts, so an approval for the rest
    /// of its session cannot be used by another program.
    #[serde(default)]
    session: Option<String>,
    method: String,
    #[serde(default)]
    params: Value,
}

async fn serve_connection(stream: UnixStream, token: &str, cx: &mut AsyncApp) -> Result<()> {
    let (reader, mut writer) = futures::AsyncReadExt::split(stream);
    let mut lines = BufReader::new(futures::AsyncReadExt::take(reader, u64::MAX)).lines();
    while let Some(line) = lines.next().await {
        let line = line?;
        if line.len() as u64 > MAX_REQUEST_BYTES {
            return Err(anyhow!("request too large"));
        }
        let response = match serde_json::from_str::<Request>(&line) {
            Err(error) => error_response(&format!("invalid request: {error}")),
            Ok(request) if !tokens_match(&request.token, token) => error_response("invalid token"),
            Ok(request) => match handle_request(
                &request.method,
                with_client(request.params, request.client, request.session),
                cx,
            )
            .await
            {
                Ok(result) => json!({ "ok": true, "result": result }),
                Err(error) => error_response(&format!("{error:#}")),
            },
        };
        let mut bytes = serde_json::to_vec(&response)?;
        bytes.push(b'\n');
        writer.write_all(&bytes).await?;
    }
    Ok(())
}

/// Adds who is asking to the parameters, under names no tool uses.
fn with_client(params: Value, client: Option<String>, session: Option<String>) -> Value {
    let mut params = match params {
        Value::Object(params) => params,
        _ => serde_json::Map::new(),
    };
    let client = client
        .map(|client| client.trim().chars().take(60).collect::<String>())
        .filter(|client| !client.is_empty())
        .unwrap_or_else(|| "an MCP client".to_string());
    params.insert("_client".to_string(), Value::String(client));
    // Taken only from the request itself, never the arguments, and ignored when too
    // short to be unguessable.
    params.remove("_session");
    if let Some(session) = session.filter(|session| (16..=100).contains(&session.len())) {
        params.insert("_session".to_string(), Value::String(session));
    }
    Value::Object(params)
}

fn error_response(message: &str) -> Value {
    json!({ "ok": false, "error": message })
}

/// Compared without stopping at the first difference.
fn tokens_match(given: &str, expected: &str) -> bool {
    given.len() == expected.len()
        && given
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |difference, (a, b)| difference | (a ^ b))
            == 0
}

pub(crate) async fn handle_request(
    method: &str,
    params: Value,
    cx: &mut AsyncApp,
) -> Result<Value> {
    match method {
        "list_projects" => cx.update(|cx| list_projects(cx)),
        "list_threads" => cx.update(|cx| list_threads(params, cx)),
        "get_thread" => get_thread(params, cx).await,
        "get_handoff" => get_handoff(params, cx).await,
        "get_usage" => cx.update(|cx| Ok(get_usage(cx))),
        "get_workflow" => cx.update(|cx| get_workflow(params, cx)),
        "get_permissions" => cx.update(|cx| Ok(Policy::current(cx).describe())),
        "list_prompts" => prompts::list_prompts(params, cx).await,
        "claim_thread" | "create_thread" | "set_model" | "archive_thread" => {
            wait_for_answer(method, params, cx).await
        }
        "release_thread" => actions::release_thread(params, cx).await,
        "send_message" => actions::send_message(params, cx).await,
        "cancel_turn" => actions::cancel_turn(params, cx).await,
        "rename_thread" => actions::rename_thread(params, cx).await,
        "open_a2ui_preview" => preview::open_a2ui_preview(params, cx).await,
        "show_a2ui_preview" => preview::show_a2ui_preview(params, cx).await,
        "wait_for_form_answer" => preview::wait_for_form_answer(params, cx).await,
        "get_openui_prompt" => Ok(a2ui_preview::openui::prompt()),
        other => Err(anyhow!("unknown method {other:?}")),
    }
}

type PendingRequest = Shared<Task<Result<Value, String>>>;

/// Requests that are, or were, waiting for your answer, by caller and arguments.
#[derive(Default)]
struct PendingRequests(HashMap<String, PendingRequest>);

impl Global for PendingRequests {}

/// What makes two calls the same request: a program repeating itself may
/// reorder its arguments, spell out an absent one as `null`, or respace its text.
fn request_key(method: &str, params: &Value) -> String {
    let arguments: std::collections::BTreeMap<_, _> = params
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, value)| !value.is_null())
        .map(|(name, value)| match value.as_str() {
            Some(text) if name == "text" => (name, Value::from(text.trim())),
            _ => (name, value.clone()),
        })
        .collect();
    format!("{method} {}", json!(arguments))
}

/// Runs a request that may ask you, but answers the caller within
/// `WAIT_FOR_ANSWER` either way. A request still waiting for you keeps waiting,
/// and the same call again picks it up instead of asking twice or doing it twice.
async fn wait_for_answer(method: &str, params: Value, cx: &mut AsyncApp) -> Result<Value> {
    // The arguments include who is calling, so nobody else can pick up the answer.
    let key = request_key(method, &params);
    let request = cx.update(|cx| {
        if let Some(request) = cx.default_global::<PendingRequests>().0.get(&key) {
            return request.clone();
        }
        let request = cx
            .spawn({
                let method = method.to_string();
                async move |cx| {
                    let result = match method.as_str() {
                        "claim_thread" => actions::claim_thread(params, cx).await,
                        "set_model" => actions::set_model(params, cx).await,
                        "create_thread" => actions::create_thread(params, cx).await,
                        "archive_thread" => actions::archive_thread(params, cx).await,
                        other => Err(anyhow!("{other:?} does not wait for an answer")),
                    };
                    result.map_err(|error| format!("{error:#}"))
                }
            })
            .shared();
        cx.default_global::<PendingRequests>()
            .0
            .insert(key.clone(), request.clone());
        cx.spawn({
            let request = request.clone();
            let key = key.clone();
            async move |cx| {
                request.clone().await.ok();
                cx.background_executor()
                    .timer(KEEP_UNCOLLECTED_ANSWER)
                    .await;
                cx.update(|cx| forget_request(&key, &request, cx));
            }
        })
        .detach();
        request
    });

    let timeout = cx.background_executor().timer(WAIT_FOR_ANSWER);
    match futures::future::select(request.clone(), std::pin::pin!(timeout)).await {
        Either::Left((result, _)) => {
            cx.update(|cx| forget_request(&key, &request, cx));
            result.map_err(|error| anyhow!(error))
        }
        Either::Right(_) => Ok(json!({
            "status": "waiting_for_approval",
            "message": format!(
                "Not done yet: waiting for the person to answer in Zed, or for the agent. Call {method} again with the same arguments to keep waiting: that will not ask them twice{}.",
                if method == "create_thread" { " or start a second thread" } else { "" }
            ),
        })),
    }
}

fn forget_request(key: &str, request: &PendingRequest, cx: &mut App) {
    let requests = &mut cx.default_global::<PendingRequests>().0;
    if requests
        .get(key)
        .is_some_and(|pending| pending.ptr_eq(request))
    {
        requests.remove(key);
    }
}

/// The conversations open in an agent panel, with the window each is in.
pub(crate) fn live_conversation_views(
    cx: &App,
) -> Vec<(gpui::WindowHandle<MultiWorkspace>, Entity<ConversationView>)> {
    let mut views = Vec::new();
    for window in cx.windows() {
        let Some(window) = window.downcast::<MultiWorkspace>() else {
            continue;
        };
        let Ok(multi_workspace) = window.read(cx) else {
            continue;
        };
        for workspace in multi_workspace.workspaces() {
            let Some(panel) = workspace.read(cx).panel::<AgentPanel>(cx) else {
                continue;
            };
            for view in panel.read(cx).conversation_views() {
                views.push((window, view));
            }
        }
    }
    views
}

/// Whether programs may see and act on a thread. The overseer is a program that
/// uses these tools, so its own thread is out of reach: it can never list, claim
/// or message itself.
fn is_in_reach(metadata: &ThreadMetadata, policy: &Policy) -> bool {
    !crate::overseer::is_overseer(&metadata.agent_id)
        && policy.includes(metadata.folder_paths().paths().iter().map(|p| p.as_path()))
}

/// Threads in a panel that are not saved yet, because their agent is still
/// starting or could not start. Lookups must still find them.
fn unsaved_threads(cx: &App) -> Vec<Value> {
    let policy = Policy::current(cx);
    let store = ThreadMetadataStore::global(cx).read(cx);
    live_conversation_views(cx)
        .into_iter()
        .filter_map(|(_, view)| {
            let view = view.read(cx);
            let agent_id = view.agent_key().id();
            let project = view.project().read(cx);
            let worktree_paths = project.worktree_paths(cx);
            let folders = worktree_paths.folder_path_list().paths();
            if store.entry(view.thread_id).is_some()
                || crate::overseer::is_overseer(&agent_id)
                || !policy.includes(folders.iter().map(|path| path.as_path()))
            {
                return None;
            }
            let (status, message) = match view.load_error() {
                Some(error) => ("failed_to_start", error.to_string()),
                None => (
                    "starting",
                    "Still starting: its agent is not ready yet. Look again shortly. If this \
                     lasts, the thread may need attention in Zed, such as signing in."
                        .to_string(),
                ),
            };
            Some(json!({
                "id": view.thread_id.to_key_string(),
                "title": view.title(cx),
                "agent": agent_id.to_string(),
                "status": status,
                "message": message,
                "open": true,
                "host": host_name(project.remote_connection_options(cx)),
                "folders": folders,
            }))
        })
        .collect()
}

fn unsaved_thread(id: &str, cx: &App) -> Option<Value> {
    unsaved_threads(cx)
        .into_iter()
        .find(|thread| thread["id"] == id)
}

/// A thread by id. A thread out of reach looks exactly like one that does not
/// exist.
fn find_thread_metadata(id: &str, cx: &App) -> Result<ThreadMetadata> {
    let policy = Policy::current(cx);
    ThreadMetadataStore::global(cx)
        .read(cx)
        .entries()
        .find(|metadata| metadata.thread_id.to_key_string() == id)
        .filter(|metadata| is_in_reach(metadata, &policy))
        .cloned()
        .with_context(|| match unsaved_thread(id, cx) {
            Some(thread) if thread["status"] == "starting" => {
                format!("thread {id} is still starting")
            }
            Some(thread) => format!("thread {id} failed to start: {}", thread["message"]),
            None => format!("no thread with id {id}"),
        })
}

fn truncate_for_prompt(text: &str) -> String {
    const MAX: usize = 600;
    if text.chars().count() <= MAX {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(MAX).collect();
    cut.push('…');
    cut
}

fn workspaces(cx: &App) -> Vec<Entity<Workspace>> {
    cx.windows()
        .into_iter()
        .filter_map(|window| window.downcast::<MultiWorkspace>())
        .filter_map(|window| window.read(cx).ok())
        .flat_map(|multi_workspace| multi_workspace.workspaces().cloned().collect::<Vec<_>>())
        .collect()
}

/// The name `create_thread` takes to say which machine a project is on.
fn host_name(host: Option<&RemoteConnectionOptions>) -> String {
    host.map_or_else(|| "local".to_string(), |host| host.display_name())
}

fn list_projects(cx: &App) -> Result<Value> {
    let policy = Policy::current(cx);
    let mut projects = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for window in cx.windows() {
        let Some(window) = window.downcast::<MultiWorkspace>() else {
            continue;
        };
        let Ok(multi_workspace) = window.read(cx) else {
            continue;
        };
        // The sidebar's project groups, plus every open workspace's own project:
        // a project that is open but not yet in a group is still open.
        let group_keys = multi_workspace
            .project_groups(cx)
            .into_iter()
            .map(|group| group.key);
        let workspace_keys = multi_workspace
            .workspaces()
            .map(|workspace| workspace.read(cx).project_group_key(cx))
            .collect::<Vec<_>>();
        for key in group_keys.chain(workspace_keys) {
            let paths: Vec<_> = key
                .path_list()
                .paths()
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect();
            let kind = match key.host() {
                None => "local",
                Some(host) => host.connection_type(),
            };
            let identity = key.host().map(|host| host.identity().into_owned());
            if paths.is_empty()
                || !policy.includes(key.path_list().paths().iter().map(|p| p.as_path()))
                || !seen.insert((paths.clone(), identity))
            {
                continue;
            }
            projects.push(json!({
                "name": paths
                    .first()
                    .and_then(|path| path.rsplit('/').next())
                    .unwrap_or_default(),
                "paths": paths,
                "kind": kind,
                "host": host_name(key.host()),
            }));
        }
    }
    Ok(json!({ "projects": projects }))
}

#[derive(Default, Deserialize)]
struct ListThreadsParams {
    /// Only threads whose folders contain this text.
    project: Option<String>,
    #[serde(default)]
    include_archived: bool,
    limit: Option<usize>,
}

fn live_statuses(cx: &App) -> HashMap<ThreadId, &'static str> {
    live_threads(cx)
        .into_iter()
        .map(|(thread_id, thread)| (thread_id, thread_status(thread.read(cx))))
        .collect()
}

fn thread_status(thread: &AcpThread) -> &'static str {
    if thread.is_waiting_for_confirmation() {
        "waiting_for_confirmation"
    } else if thread.status() == ThreadStatus::Generating {
        "running"
    } else {
        "idle"
    }
}

/// The Claude plan limits, and what each open thread has cost so far.
fn get_usage(cx: &App) -> Value {
    let usage = ClaudeUsage::current(Utc::now(), cx);
    let window = |window: Option<UsageWindow>| {
        window.map(|window| {
            json!({
                "used_percent": window.used_percent(),
                "resets_at": window.resets_at.to_rfc3339(),
            })
        })
    };
    let costs = live_threads(cx)
        .into_iter()
        .filter_map(|(thread_id, thread)| Some((thread_id, thread.read(cx).cost()?.clone())));
    let threads = thread_cost_rows(costs, cx);
    json!({
        "limits": usage.map(|usage| json!({
            "five_hour": window(usage.five_hour),
            "seven_day": window(usage.seven_day),
            "updated_at": usage.updated_at.to_rfc3339(),
        })),
        "threads": threads,
    })
}

/// Dearest first, leaving out threads outside the folders thread control is limited to.
fn thread_cost_rows(
    costs: impl IntoIterator<Item = (ThreadId, SessionCost)>,
    cx: &App,
) -> Vec<Value> {
    let policy = Policy::current(cx);
    let store = ThreadMetadataStore::global(cx).read(cx);
    let mut costs: Vec<_> = costs
        .into_iter()
        .filter_map(|(thread_id, cost)| {
            let metadata = store.entry(thread_id).filter(|metadata| {
                policy.includes(metadata.folder_paths().paths().iter().map(|p| p.as_path()))
            })?;
            Some((metadata, cost))
        })
        .collect();
    costs.sort_by(|(_, a), (_, b)| b.amount.total_cmp(&a.amount));
    costs
        .into_iter()
        .map(|(metadata, cost)| {
            json!({
                "id": metadata.thread_id.to_key_string(),
                "title": metadata.display_title(),
                "cost": { "amount": cost.amount, "currency": cost.currency.to_string() },
            })
        })
        .collect()
}

fn list_threads(params: Value, cx: &App) -> Result<Value> {
    let params: ListThreadsParams = serde_json::from_value(params).unwrap_or_default();
    let limit = params
        .limit
        .unwrap_or(DEFAULT_THREAD_LIMIT)
        .min(MAX_THREAD_LIMIT);
    let statuses = live_statuses(cx);
    let live_views = live_conversation_views(cx);
    let lineage = ThreadLineage::try_global(cx);
    let policy = Policy::current(cx);
    let store = ThreadMetadataStore::global(cx).read(cx);

    let mut threads: Vec<&ThreadMetadata> = store
        .entries()
        .filter(|metadata| params.include_archived || !metadata.archived)
        .filter(|metadata| is_in_reach(metadata, &policy))
        .filter(|metadata| {
            params.project.as_ref().is_none_or(|project| {
                metadata
                    .folder_paths()
                    .paths()
                    .iter()
                    .any(|path| path.to_string_lossy().contains(project.as_str()))
            })
        })
        .collect();
    threads.sort_by_key(|metadata| {
        std::cmp::Reverse(metadata.interacted_at.unwrap_or(metadata.updated_at))
    });
    let unsaved: Vec<Value> = unsaved_threads(cx)
        .into_iter()
        .filter(|thread| {
            params.project.as_ref().is_none_or(|project| {
                thread["folders"].as_array().is_some_and(|folders| {
                    folders.iter().any(|folder| {
                        folder
                            .as_str()
                            .is_some_and(|folder| folder.contains(project.as_str()))
                    })
                })
            })
        })
        .collect();
    let total = unsaved.len() + threads.len();

    // Unsaved threads are the newest, so they come first.
    let saved = threads.into_iter().map(|metadata| {
        json!({
            "id": metadata.thread_id.to_key_string(),
            "title": metadata.display_title(),
            "link": metadata.session_id.clone().map(|id| {
                let name = metadata.display_title().to_string();
                MentionUri::Thread { id, name }.to_uri().to_string()
            }),
            "agent": metadata.agent_id.to_string(),
            "status": statuses.get(&metadata.thread_id).copied().unwrap_or("idle"),
            "open": statuses.contains_key(&metadata.thread_id),
            "parent_thread_id": lineage
                .as_ref()
                .and_then(|lineage| lineage.read(cx).parent(metadata.thread_id))
                .map(|parent| parent.to_key_string()),
            "draft": metadata.is_draft(),
            "archived": metadata.archived,
            "claimed_by": claims::holder(metadata.thread_id, cx),
            "model": model::current_or_unknown(
                live_views
                    .iter()
                    .find(|(_, view)| view.read(cx).thread_id == metadata.thread_id)
                    .and_then(|(_, view)| model::current(view, cx)),
            ),
            "created_at": metadata.created_at,
            "updated_at": metadata.updated_at,
            "last_interacted_at": metadata.interacted_at,
            "host": host_name(metadata.remote_connection.as_ref()),
            "folders": metadata
                .folder_paths()
                .paths()
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
        })
    });
    let threads: Vec<Value> = unsaved.into_iter().chain(saved).take(limit).collect();
    Ok(json!({ "total": total, "threads": threads }))
}

#[derive(Deserialize)]
struct GetWorkflowParams {
    id: String,
}

fn get_workflow(params: Value, cx: &App) -> Result<Value> {
    let params: GetWorkflowParams =
        serde_json::from_value(params).context("get_workflow needs an id")?;
    let metadata = find_thread_metadata(&params.id, cx)?;
    let policy = Policy::current(cx);
    let include = |metadata: &ThreadMetadata| is_in_reach(metadata, &policy);
    Ok(workflow(metadata.thread_id, &include, cx))
}

/// The root of the workflow containing `thread_id`. A parent that is gone or
/// not included ends the walk up.
pub(crate) fn workflow_root(
    thread_id: ThreadId,
    include: &dyn Fn(&ThreadMetadata) -> bool,
    cx: &App,
) -> ThreadId {
    let store = ThreadMetadataStore::global(cx).read(cx);
    let Some(lineage) = ThreadLineage::try_global(cx) else {
        return thread_id;
    };
    let lineage = lineage.read(cx);
    let mut root = thread_id;
    let mut seen = HashSet::from([root]);
    while let Some(parent) = lineage.parent(root).filter(|parent| {
        store
            .entry(*parent)
            .is_some_and(|metadata| include(metadata))
    }) {
        if !seen.insert(parent) {
            break;
        }
        root = parent;
    }
    root
}

/// The workflow containing `thread_id`: its root and every thread below it.
pub(crate) fn workflow(
    thread_id: ThreadId,
    include: &dyn Fn(&ThreadMetadata) -> bool,
    cx: &App,
) -> Value {
    let root = workflow_root(thread_id, include, cx);
    json!({ "root": root.to_key_string(), "nodes": subtree(root, include, cx) })
}

/// The nodes of `root` and of every thread below it.
pub(crate) fn subtree(
    root: ThreadId,
    include: &dyn Fn(&ThreadMetadata) -> bool,
    cx: &App,
) -> Vec<Value> {
    let store = ThreadMetadataStore::global(cx).read(cx);
    let visible = |id: ThreadId| store.entry(id).filter(|metadata| include(metadata));
    let lineage = ThreadLineage::try_global(cx);

    let statuses = live_statuses(cx);
    let models = live_models(cx);
    let live_threads = live_threads(cx);
    let mut nodes = Vec::new();
    let mut queue = VecDeque::from([(root, None)]);
    let mut visited = HashSet::new();
    while let Some((id, parent)) = queue.pop_front() {
        if !visited.insert(id) {
            continue;
        }
        let Some(metadata) = visible(id) else {
            continue;
        };
        nodes.push(json!({
            "id": id.to_key_string(),
            "parent_thread_id": parent.map(|parent: ThreadId| parent.to_key_string()),
            "kind": "thread",
            "title": metadata.display_title(),
            "agent": metadata.agent_id.to_string(),
            "model": models.get(&id),
            "status": statuses.get(&id).copied().unwrap_or("idle"),
            "open": statuses.contains_key(&id),
        }));
        if let Some(thread) = live_threads.get(&id) {
            nodes.extend(subagent_nodes(
                id,
                metadata.agent_id.as_ref(),
                thread.read(cx),
                cx,
            ));
        }
        let mut children = lineage
            .as_ref()
            .map(|lineage| lineage.read(cx).children(id))
            .unwrap_or_default();
        children.sort_by_key(|child| store.entry(*child).and_then(|metadata| metadata.created_at));
        queue.extend(children.into_iter().map(|child| (child, Some(id))));
    }
    nodes
}

/// Every workflow with a thread used since `since`, most recently used first,
/// grouped by the project of the workflow's root: `(project name, nodes)`.
pub(crate) fn recent_workflows(
    since: DateTime<Utc>,
    include: &dyn Fn(&ThreadMetadata) -> bool,
    cx: &App,
) -> Vec<(String, Vec<Value>)> {
    let store = ThreadMetadataStore::global(cx).read(cx);
    let last_used =
        |metadata: &ThreadMetadata| metadata.interacted_at.unwrap_or(metadata.updated_at);
    let mut recent: Vec<&ThreadMetadata> = store
        .entries()
        .filter(|metadata| !metadata.archived && !metadata.is_draft() && include(metadata))
        .filter(|metadata| last_used(metadata) >= since)
        .collect();
    recent.sort_by_key(|metadata| std::cmp::Reverse(last_used(metadata)));

    let mut roots = HashSet::new();
    let mut projects: Vec<(String, Vec<Value>)> = Vec::new();
    for metadata in recent {
        let root = workflow_root(metadata.thread_id, include, cx);
        if !roots.insert(root) {
            continue;
        }
        let project = store.entry(root).map(project_name).unwrap_or_default();
        let nodes = match workflow(root, include, cx)["nodes"].take() {
            Value::Array(nodes) => nodes,
            _ => Vec::new(),
        };
        match projects.iter_mut().find(|(name, _)| *name == project) {
            Some((_, project_nodes)) => project_nodes.extend(nodes),
            None => projects.push((project, nodes)),
        }
    }
    projects
}

fn project_name(metadata: &ThreadMetadata) -> String {
    let names: Vec<String> = metadata
        .folder_paths()
        .paths()
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    if names.is_empty() {
        "No project".to_string()
    } else {
        names.join(", ")
    }
}

fn live_threads(cx: &App) -> HashMap<ThreadId, Entity<AcpThread>> {
    let mut threads = HashMap::new();
    for workspace in workspaces(cx) {
        let Some(panel) = workspace.read(cx).panel::<AgentPanel>(cx) else {
            continue;
        };
        for view in panel.read(cx).conversation_views() {
            let view = view.read(cx);
            if let Some(thread) = view.root_thread(cx) {
                threads.insert(view.thread_id, thread);
            }
        }
    }
    threads
}

/// The model each open thread is using, for agents that let Zed pick one.
fn live_models(cx: &App) -> HashMap<ThreadId, SharedString> {
    let mut models = HashMap::new();
    for workspace in workspaces(cx) {
        let Some(panel) = workspace.read(cx).panel::<AgentPanel>(cx) else {
            continue;
        };
        for view in panel.read(cx).conversation_views() {
            let view = view.read(cx);
            let Some(selector) = view
                .root_thread_view()
                .and_then(|thread_view| thread_view.read(cx).model_selector.clone())
            else {
                continue;
            };
            if let Some(model) = selector.read(cx).active_model(cx) {
                models.insert(view.thread_id, model.name.clone());
            }
        }
    }
    models
}

/// Subagents have no sidebar metadata, so only threads open in a panel show
/// them: `spawn_agent` subagents from the parent's tool calls, then subagent
/// sessions an external agent announced with `subagent_update` (for example
/// Claude Code's own subagents).
fn subagent_nodes(parent: ThreadId, agent: &str, thread: &AcpThread, cx: &App) -> Vec<Value> {
    let mut nodes = tool_call_subagent_nodes(parent, thread);
    let mut seen: HashSet<String> = nodes
        .iter()
        .filter_map(|node| node["id"].as_str().map(str::to_string))
        .collect();
    for subagent in thread.subagents() {
        let subagent = subagent.read(cx);
        let id = subagent.session_id().to_string();
        if !seen.insert(id.clone()) {
            continue;
        }
        let title = subagent
            .subagent_association()
            .and_then(|association| association.title.clone())
            .or_else(|| subagent.title())
            .unwrap_or_else(|| "Subagent".into());
        nodes.push(json!({
            "id": id,
            "parent_thread_id": parent.to_key_string(),
            "kind": "subagent",
            "title": title,
            "agent": agent,
            "model": Value::Null,
            "status": thread_status(subagent),
            "open": false,
        }));
    }
    nodes
}

fn tool_call_subagent_nodes(parent: ThreadId, thread: &AcpThread) -> Vec<Value> {
    thread
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            AgentThreadEntry::ToolCall(call) => Some(call),
            _ => None,
        })
        .filter_map(|call| {
            let info = call.subagent_session_info.as_ref()?;
            let label = call
                .raw_input
                .as_ref()
                .and_then(|input| input.get("label"))
                .and_then(Value::as_str)
                .unwrap_or("Subagent");
            Some(json!({
                "id": info.session_id.to_string(),
                "parent_thread_id": parent.to_key_string(),
                "kind": "subagent",
                "title": label,
                "agent": agent::ZED_AGENT_ID.to_string(),
                "model": Value::Null,
                "status": tool_call_status(call.status()),
                "open": false,
            }))
        })
        .collect()
}

fn tool_call_status(status: ToolCallStatus) -> &'static str {
    match status {
        ToolCallStatus::Pending | ToolCallStatus::InProgress | ToolCallStatus::Paused => "running",
        ToolCallStatus::WaitingForConfirmation => "waiting_for_confirmation",
        ToolCallStatus::Completed => "done",
        ToolCallStatus::Failed | ToolCallStatus::Rejected | ToolCallStatus::Canceled => "failed",
    }
}

#[derive(Deserialize)]
struct GetThreadParams {
    id: String,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

async fn get_thread(params: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: GetThreadParams =
        serde_json::from_value(params).context("get_thread needs an id")?;
    let limit = params
        .limit
        .unwrap_or(DEFAULT_ENTRY_LIMIT)
        .min(MAX_ENTRY_LIMIT);

    if let Some(thread) = cx.update(|cx| unsaved_thread(&params.id, cx)) {
        return Ok(thread);
    }
    let (metadata, source) = resolve_source(&params.id, cx)?;

    let (status, entries): (&str, Vec<Value>) = match source {
        Source::Live(thread) => cx.update(|cx| {
            let thread = thread.read(cx);
            let entries = thread
                .entries()
                .iter()
                .enumerate()
                .map(|(index, entry)| entry_json(index, entry, cx))
                .collect();
            (thread_status(thread), entries)
        }),
        Source::External(metadata) => {
            let thread = load_external_thread(&metadata, cx).await?;
            cx.update(|cx| {
                let thread = thread.read(cx);
                let entries = thread
                    .entries()
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| entry_json(index, entry, cx))
                    .collect();
                ("idle", entries)
            })
        }
        Source::Saved(session_id) => {
            let load = cx.update(|cx| {
                ThreadStore::global(cx).update(cx, |store, cx| store.load_thread(session_id, cx))
            });
            let thread = load.await?.context("the saved thread could not be found")?;
            let entries = thread
                .messages
                .iter()
                .enumerate()
                .map(|(index, message)| {
                    json!({
                        "index": index,
                        "role": message_role(message),
                        "text": truncate(message.to_markdown()),
                    })
                })
                .collect();
            ("idle", entries)
        }
    };

    let total_entries = entries.len();
    let entries: Vec<Value> = entries
        .into_iter()
        .skip(params.offset)
        .take(limit)
        .collect();
    let mut result = json!({
        "id": metadata.thread_id.to_key_string(),
        "title": metadata.display_title(),
        "agent": metadata.agent_id.to_string(),
        "status": status,
        "archived": metadata.archived,
        "claimed_by": cx.update(|cx| claims::holder(metadata.thread_id, cx)),
        "total_entries": total_entries,
        "offset": params.offset,
        "entries": entries,
    });
    cx.update(|cx| model::report(metadata.thread_id, &mut result, cx));
    Ok(result)
}

enum Source {
    Live(Entity<AcpThread>),
    /// A thread of Zed's own agent, saved in the threads database.
    Saved(acp::SessionId),
    /// A thread of an external agent, whose history the agent keeps and
    /// replays when the thread is loaded.
    External(ThreadMetadata),
}

/// Finds a thread and where its history is to be had from.
fn resolve_source(id: &str, cx: &mut AsyncApp) -> Result<(ThreadMetadata, Source)> {
    cx.update(|cx| -> Result<_> {
        let metadata = find_thread_metadata(id, cx)?;

        for workspace in workspaces(cx) {
            let Some(panel) = workspace.read(cx).panel::<AgentPanel>(cx) else {
                continue;
            };
            for view in panel.read(cx).conversation_views() {
                let view = view.read(cx);
                if view.thread_id == metadata.thread_id
                    && let Some(thread) = view.root_thread(cx)
                {
                    return Ok((metadata, Source::Live(thread)));
                }
            }
        }

        let session_id = metadata
            .session_id
            .clone()
            .context("this thread is a draft and has no messages")?;
        if metadata.agent_id.as_ref() == agent::ZED_AGENT_ID.as_ref() {
            Ok((metadata, Source::Saved(session_id)))
        } else {
            Ok((metadata.clone(), Source::External(metadata)))
        }
    })
}

#[derive(Deserialize)]
struct GetHandoffParams {
    id: String,
    /// How many of the latest messages to include.
    recent: Option<usize>,
}

async fn get_handoff(params: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: GetHandoffParams =
        serde_json::from_value(params).context("get_handoff needs an id")?;
    if let Some(thread) = cx.update(|cx| unsaved_thread(&params.id, cx)) {
        return Ok(thread);
    }
    handoff_json(&params.id, params.recent, cx).await
}

/// Where a thread stands, for a program about to carry on the work itself.
pub(crate) async fn handoff_json(
    id: &str,
    recent: Option<usize>,
    cx: &mut AsyncApp,
) -> Result<Value> {
    let (metadata, source) = resolve_source(id, cx)?;
    let (digest, status) = match source {
        Source::Live(thread) => cx.update(|cx| {
            let thread = thread.read(cx);
            (
                handoff::Digest::from_thread(thread, cx),
                handoff::status_name(thread),
            )
        }),
        Source::External(metadata) => {
            let thread = load_external_thread(&metadata, cx).await?;
            cx.update(|cx| (handoff::Digest::from_thread(thread.read(cx), cx), "idle"))
        }
        Source::Saved(session_id) => {
            let load = cx.update(|cx| {
                ThreadStore::global(cx).update(cx, |store, cx| store.load_thread(session_id, cx))
            });
            let thread = load.await?.context("the saved thread could not be found")?;
            let messages = thread
                .messages
                .iter()
                .filter_map(|message| match message_role(message) {
                    "other" => None,
                    role => Some((role, message.to_markdown())),
                })
                .collect();
            (handoff::Digest::from_messages(messages), "idle")
        }
    };
    let claimed_by = cx.update(|cx| claims::holder(metadata.thread_id, cx));
    let mut value = digest.to_json(
        recent.unwrap_or(handoff::DEFAULT_RECENT_MESSAGES),
        status,
        claimed_by,
    );
    value["id"] = json!(id);
    value["title"] = json!(metadata.display_title());
    value["agent"] = json!(metadata.agent_id.to_string());
    value["folders"] = json!(
        metadata
            .folder_paths()
            .paths()
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    );
    cx.update(|cx| model::report(metadata.thread_id, &mut value, cx));
    Ok(value)
}

/// Replays an external agent's thread in the background, without opening it in
/// any panel. The agent already has to be running for one of the panels.
async fn load_external_thread(
    metadata: &ThreadMetadata,
    cx: &mut AsyncApp,
) -> Result<Entity<AcpThread>> {
    let session_id = metadata
        .session_id
        .clone()
        .context("this thread has no session")?;
    let agent = crate::Agent::from(metadata.agent_id.clone());

    let (connection_task, project) = cx
        .update(|cx| -> Result<_> {
            for workspace in workspaces(cx) {
                if workspace.read(cx).project().read(cx).remote_connection_options(cx)
                    != metadata.remote_connection.as_ref()
                {
                    continue;
                }
                let Some(panel) = workspace.read(cx).panel::<AgentPanel>(cx) else {
                    continue;
                };
                let store = panel.read(cx).agent_connection_store().clone();
                let Some(entry) = store.read(cx).entry(&agent) else {
                    continue;
                };
                let project = workspace.read(cx).project().clone();
                return Ok((entry.read(cx).wait_for_connection(), project));
            }
            Err(anyhow!(
                "{} is not running in Zed, so this thread's history is not available. Open the thread in Zed once to start it.",
                metadata.agent_id
            ))
        })?;

    let connection = connection_task
        .await
        .map_err(|error| anyhow!("{} could not start: {error}", metadata.agent_id))?
        .connection;
    let work_dirs = metadata.folder_paths().clone();
    let title = Some(metadata.display_title());
    let load = cx.update(|cx| connection.load_session(session_id, project, work_dirs, title, cx));
    load.await
        .with_context(|| format!("{} could not load this thread", metadata.agent_id))
}

fn entry_json(index: usize, entry: &acp_thread::AgentThreadEntry, cx: &App) -> Value {
    use acp_thread::AgentThreadEntry;
    let role = match entry {
        AgentThreadEntry::UserMessage(_) => "user",
        AgentThreadEntry::AssistantMessage(_) => "assistant",
        AgentThreadEntry::ToolCall(_) => "tool_call",
        _ => "other",
    };
    let mut value = json!({
        "index": index,
        "role": role,
        "text": truncate(entry.to_markdown(cx)),
    });
    match entry {
        AgentThreadEntry::UserMessage(message) => {
            value["sent_at"] = json!(message.created_at);
        }
        AgentThreadEntry::AssistantMessage(message) => {
            value["sent_at"] = json!(message.created_at);
        }
        AgentThreadEntry::ToolCall(call) => {
            value["status"] = json!(call.status().to_string());
        }
        _ => {}
    }
    value
}

fn message_role(message: &agent::Message) -> &'static str {
    match message {
        agent::Message::User(_) => "user",
        agent::Message::Agent(_) => "assistant",
        agent::Message::Resume => "other",
        agent::Message::Compaction(_) => "other",
    }
}

fn truncate(mut text: String) -> String {
    if text.len() > MAX_ENTRY_CHARS {
        let mut end = MAX_ENTRY_CHARS;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n[truncated]");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use gpui::TestAppContext;
    use project::WorktreePaths;
    use std::io::{BufRead as _, Write as _};
    use std::time::Duration;
    use util::path_list::PathList;

    fn init_test(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            release_channel::init("0.0.0".parse().unwrap(), cx);
            ThreadMetadataStore::init_global(cx);
            ThreadStore::init_global(cx);
        });
        cx.run_until_parked();
    }

    fn save_thread(title: &str, folder: &str, archived: bool, cx: &mut TestAppContext) -> ThreadId {
        let thread_id = ThreadId::new();
        cx.update(|cx| {
            let paths = PathList::new(&[std::path::Path::new(folder)]);
            let now = Utc::now();
            ThreadMetadataStore::global(cx).update(cx, |store, cx| {
                store.save(
                    ThreadMetadata {
                        thread_id,
                        session_id: Some(acp::SessionId::new(title)),
                        agent_id: agent::ZED_AGENT_ID.clone(),
                        title: Some(title.to_string().into()),
                        title_override: None,
                        updated_at: now,
                        created_at: Some(now),
                        interacted_at: None,
                        worktree_paths: WorktreePaths::from_folder_paths(&paths),
                        remote_connection: None,
                        archived,
                    },
                    cx,
                );
            });
        });
        cx.run_until_parked();
        thread_id
    }

    fn set_parent(child: ThreadId, parent: ThreadId, cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::thread_lineage::init(cx);
            if let Some(lineage) = ThreadLineage::try_global(cx) {
                lineage.update(cx, |lineage, cx| lineage.set_parent(child, parent, cx));
            }
        });
    }

    fn workflow_parents(workflow: &Value) -> Vec<(String, Option<String>)> {
        workflow["nodes"]
            .as_array()
            .map(|nodes| {
                nodes
                    .iter()
                    .map(|node| {
                        (
                            node["title"].as_str().unwrap_or_default().to_string(),
                            node["parent_thread_id"].as_str().map(str::to_string),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn test_a_repeated_call_is_recognised_however_it_is_written() {
        let key = |params| request_key("create_thread", &params);
        let first = key(json!({ "project": "/p", "text": "go", "_client": "a" }));
        assert_eq!(
            first,
            key(json!({ "_client": "a", "host": null, "text": " go\n", "project": "/p" }))
        );
        assert_ne!(
            first,
            key(json!({ "project": "/p", "text": "go", "_client": "b" }))
        );
        assert_ne!(
            first,
            key(json!({ "project": "/p", "text": "go", "host": "studio", "_client": "a" }))
        );
    }

    #[gpui::test]
    async fn test_only_the_methods_that_may_ask_wait_for_an_answer(cx: &mut TestAppContext) {
        init_test(cx);
        let error = cx
            .spawn(async move |cx| {
                wait_for_answer("list_threads", json!({}), &mut cx.clone()).await
            })
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("does not wait for an answer"),
            "{error:#}"
        );
    }

    #[gpui::test]
    async fn scenario_the_whole_workflow_is_returned_from_any_thread_in_it(
        cx: &mut TestAppContext,
    ) {
        init_test(cx);
        let root = save_thread("root", "/work/app", false, cx);
        let first = save_thread("first", "/work/app", false, cx);
        let second = save_thread("second", "/work/app", false, cx);
        let grandchild = save_thread("grandchild", "/work/app", false, cx);
        save_thread("unrelated", "/work/app", false, cx);
        set_parent(first, root, cx);
        set_parent(second, root, cx);
        set_parent(grandchild, first, cx);

        let workflow = handle_request_in_test(
            "get_workflow",
            json!({ "id": grandchild.to_key_string() }),
            cx,
        )
        .await
        .unwrap();
        assert_eq!(workflow["root"], root.to_key_string());
        let mut parents = workflow_parents(&workflow);
        assert_eq!(parents[0], ("root".to_string(), None));
        parents.sort();
        assert_eq!(
            parents,
            [
                ("first".to_string(), Some(root.to_key_string())),
                ("grandchild".to_string(), Some(first.to_key_string())),
                ("root".to_string(), None),
                ("second".to_string(), Some(root.to_key_string())),
            ]
        );
        assert!(
            workflow["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .all(|node| node["kind"] == "thread" && node["status"] == "idle")
        );
    }

    #[gpui::test]
    async fn scenario_a_thread_whose_parent_is_gone_is_the_root(cx: &mut TestAppContext) {
        init_test(cx);
        let child = save_thread("child", "/work/app", false, cx);
        set_parent(child, ThreadId::new(), cx);

        let workflow = cx
            .update(|cx| get_workflow(json!({ "id": child.to_key_string() }), cx))
            .unwrap();
        assert_eq!(workflow["root"], child.to_key_string());
        assert_eq!(workflow_parents(&workflow), [("child".to_string(), None)]);
    }

    fn set_last_used(thread_id: ThreadId, hours_ago: i64, cx: &mut TestAppContext) {
        cx.update(|cx| {
            ThreadMetadataStore::global(cx).update(cx, |store, cx| {
                let mut metadata = store.entry(thread_id).cloned().expect("the thread exists");
                metadata.interacted_at = Some(Utc::now() - chrono::Duration::hours(hours_ago));
                store.save(metadata, cx);
            });
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn scenario_the_overview_groups_recent_workflows_by_project(cx: &mut TestAppContext) {
        init_test(cx);
        let planner = save_thread("planner", "/work/app", false, cx);
        let worker = save_thread("worker", "/work/other", false, cx);
        set_parent(worker, planner, cx);
        let notes = save_thread("notes", "/work/docs", false, cx);
        let old = save_thread("old", "/work/app", false, cx);
        save_thread("archived", "/work/app", true, cx);
        set_last_used(worker, 0, cx);
        set_last_used(planner, 1, cx);
        set_last_used(notes, 2, cx);
        set_last_used(old, 48, cx);

        let since = Utc::now() - chrono::Duration::hours(24);
        let projects = cx.update(|cx| recent_workflows(since, &|_| true, cx));
        let summary: Vec<(String, Vec<String>)> = projects
            .iter()
            .map(|(project, nodes)| {
                let titles = nodes
                    .iter()
                    .map(|node| node["title"].as_str().unwrap_or_default().to_string())
                    .collect();
                (project.clone(), titles)
            })
            .collect();
        assert_eq!(
            summary,
            [
                (
                    "app".to_string(),
                    vec!["planner".to_string(), "worker".to_string()]
                ),
                ("docs".to_string(), vec!["notes".to_string()]),
            ]
        );
    }

    #[gpui::test]
    async fn scenario_usage_has_no_limits_until_an_agent_reports_them(cx: &mut TestAppContext) {
        init_test(cx);
        let usage = handle_request_in_test("get_usage", json!({}), cx)
            .await
            .unwrap();
        assert_eq!(usage, json!({ "limits": null, "threads": [] }));
    }

    #[gpui::test]
    async fn scenario_usage_gives_the_limits_and_the_cost_of_allowed_threads(
        cx: &mut TestAppContext,
    ) {
        init_test(cx);
        let cheap = save_thread("cheap", "/work/app", false, cx);
        let dear = save_thread("dear", "/work/app", false, cx);
        let private = save_thread("private", "/home/private", false, cx);
        let now = Utc::now();
        let resets_at = now + chrono::Duration::hours(2);
        cx.update(|cx| {
            let mut settings = AgentSettings::get_global(cx).clone();
            settings.thread_control_projects = vec!["/work".into()];
            AgentSettings::override_global(settings, cx);
            ClaudeUsage::set(
                Some(ClaudeUsage {
                    five_hour: Some(UsageWindow {
                        utilization: 0.49,
                        resets_at,
                    }),
                    seven_day: None,
                    updated_at: now,
                }),
                cx,
            );
        });

        let usage = handle_request_in_test("get_usage", json!({}), cx)
            .await
            .unwrap();
        assert_eq!(
            usage["limits"],
            json!({
                "five_hour": { "used_percent": 49, "resets_at": resets_at.to_rfc3339() },
                "seven_day": null,
                "updated_at": now.to_rfc3339(),
            })
        );

        let cost = |amount| SessionCost {
            amount,
            currency: "USD".into(),
            meta: None,
        };
        let rows = cx.update(|cx| {
            thread_cost_rows(
                [(cheap, cost(0.5)), (private, cost(9.0)), (dear, cost(2.0))],
                cx,
            )
        });
        let titles: Vec<&str> = rows
            .iter()
            .filter_map(|row| row["title"].as_str())
            .collect();
        assert_eq!(titles, ["dear", "cheap"]);
    }

    #[gpui::test]
    async fn scenario_list_threads_shows_each_thread_s_parent(cx: &mut TestAppContext) {
        init_test(cx);
        let parent = save_thread("parent", "/work/app", false, cx);
        let child = save_thread("child", "/work/app", false, cx);
        set_parent(child, parent, cx);

        let result = cx.update(|cx| list_threads(json!({}), cx)).unwrap();
        let parent_of = |title: &str| {
            result["threads"]
                .as_array()
                .unwrap()
                .iter()
                .find(|thread| thread["title"] == title)
                .map(|thread| thread["parent_thread_id"].clone())
        };
        assert_eq!(parent_of("child"), Some(json!(parent.to_key_string())));
        assert_eq!(parent_of("parent"), Some(Value::Null));
    }

    #[test]
    fn test_subagent_tool_call_statuses_map_to_workflow_statuses() {
        assert_eq!(tool_call_status(ToolCallStatus::Pending), "running");
        assert_eq!(tool_call_status(ToolCallStatus::InProgress), "running");
        assert_eq!(tool_call_status(ToolCallStatus::Paused), "running");
        assert_eq!(
            tool_call_status(ToolCallStatus::WaitingForConfirmation),
            "waiting_for_confirmation"
        );
        assert_eq!(tool_call_status(ToolCallStatus::Completed), "done");
        assert_eq!(tool_call_status(ToolCallStatus::Failed), "failed");
        assert_eq!(tool_call_status(ToolCallStatus::Rejected), "failed");
        assert_eq!(tool_call_status(ToolCallStatus::Canceled), "failed");
    }

    #[gpui::test]
    async fn test_list_threads_hides_archived_filters_by_project_and_limits(
        cx: &mut TestAppContext,
    ) {
        init_test(cx);
        save_thread("alpha", "/work/app", false, cx);
        save_thread("beta", "/work/app", true, cx);
        save_thread("gamma", "/work/lib", false, cx);

        let titles = |params: Value, cx: &mut TestAppContext| -> Vec<String> {
            let result = cx.update(|cx| list_threads(params, cx)).unwrap();
            let mut titles: Vec<String> = result["threads"]
                .as_array()
                .unwrap()
                .iter()
                .map(|thread| thread["title"].as_str().unwrap().to_string())
                .collect();
            titles.sort();
            titles
        };

        assert_eq!(titles(json!({}), cx), ["alpha", "gamma"]);
        assert_eq!(
            titles(json!({ "include_archived": true }), cx),
            ["alpha", "beta", "gamma"]
        );
        assert_eq!(titles(json!({ "project": "/work/lib" }), cx), ["gamma"]);
        assert_eq!(titles(json!({ "limit": 1 }), cx).len(), 1);

        let result = cx
            .update(|cx| list_threads(json!({ "limit": 1 }), cx))
            .unwrap();
        assert_eq!(
            result["total"], 2,
            "total counts what matched, not what was returned"
        );
        let thread = &result["threads"][0];
        assert_eq!(thread["status"], "idle");
        assert_eq!(thread["open"], false);
        assert_eq!(thread["agent"], agent::ZED_AGENT_ID.to_string());
    }

    #[gpui::test]
    async fn test_the_overseer_cannot_reach_its_own_thread(cx: &mut TestAppContext) {
        init_test(cx);
        cx.update(|cx| {
            use gpui::UpdateGlobal as _;
            settings::SettingsStore::update_global(cx, |store, cx| {
                store
                    .set_user_settings(r#"{"agent": {"thread_control": "read_write"}}"#, cx)
                    .unwrap();
            });
        });
        let overseer = save_thread("Overseer", "/code/zed", false, cx);
        let other = save_thread("Fix the bug", "/code/zed", false, cx);
        cx.update(|cx| {
            ThreadMetadataStore::global(cx).update(cx, |store, cx| {
                let mut metadata = store.entry(overseer).unwrap().clone();
                metadata.agent_id = crate::overseer::OVERSEER_AGENT_ID.into();
                store.save(metadata, cx);
            });
        });
        cx.run_until_parked();

        let listed = handle_request_in_test("list_threads", json!({}), cx)
            .await
            .unwrap();
        assert_eq!(listed["total"], 1);
        assert_eq!(listed["threads"][0]["id"], other.to_key_string());
        assert_eq!(
            listed["threads"][0]["link"],
            "zed:///agent/thread/Fix%20the%20bug?name=Fix+the+bug"
        );

        let id = overseer.to_key_string();
        for (method, params) in [
            ("get_thread", json!({ "id": id })),
            ("get_handoff", json!({ "id": id })),
            ("get_workflow", json!({ "id": id })),
            ("claim_thread", json!({ "id": id })),
            ("release_thread", json!({ "id": id })),
            ("send_message", json!({ "id": id, "text": "Hello" })),
            ("cancel_turn", json!({ "id": id })),
            ("archive_thread", json!({ "id": id })),
            ("rename_thread", json!({ "id": id, "title": "Mine" })),
        ] {
            let error = handle_request_in_test(method, params, cx)
                .await
                .expect_err(method);
            assert!(
                error.to_string().contains("no thread with id"),
                "{method}: {error}"
            );
        }
    }

    #[gpui::test]
    async fn test_get_thread_rejects_unknown_ids_and_drafts(cx: &mut TestAppContext) {
        init_test(cx);
        let error = handle_request_in_test("get_thread", json!({ "id": "nope" }), cx)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("no thread with id nope"),
            "{error}"
        );

        let error = handle_request_in_test("get_thread", json!({}), cx)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("needs an id"), "{error}");

        let error = handle_request_in_test("nonsense", json!({}), cx)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("unknown method"), "{error}");
    }

    #[gpui::test]
    async fn test_list_projects_keeps_hosts_that_share_a_folder_apart(cx: &mut TestAppContext) {
        crate::test_support::init_test(cx);
        let fs = fs::FakeFs::new(cx.executor());
        fs.insert_tree("/code/zed", json!({})).await;
        let project = project::Project::test(fs, [std::path::Path::new("/code/zed")], cx).await;
        let window = cx.add_window(|window, cx| MultiWorkspace::test_new(project, window, cx));
        window
            .update(cx, |multi_workspace, _, _| {
                for host in ["studio", "server"] {
                    multi_workspace.test_add_project_group(workspace::ProjectGroup {
                        key: project::ProjectGroupKey::new(
                            Some(RemoteConnectionOptions::Ssh(remote::SshConnectionOptions {
                                host: host.into(),
                                ..Default::default()
                            })),
                            PathList::new(&[std::path::Path::new("/code/zed")]),
                        ),
                        workspaces: Vec::new(),
                        expanded: true,
                    });
                }
            })
            .unwrap();

        let listed = handle_request_in_test("list_projects", json!({}), cx)
            .await
            .unwrap();
        let mut hosts: Vec<_> = listed["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|project| project["host"].as_str().unwrap())
            .collect();
        hosts.sort();
        assert_eq!(hosts, ["local", "server", "studio"]);
    }

    async fn handle_request_in_test(
        method: &'static str,
        params: Value,
        cx: &mut TestAppContext,
    ) -> Result<Value> {
        cx.spawn(async move |cx| handle_request(method, params, &mut cx.clone()).await)
            .await
    }

    fn read_discovery(path: &std::path::Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[gpui::test]
    async fn test_asking_with_no_zed_window_refuses_and_deny_never_asks(cx: &mut TestAppContext) {
        use gpui::UpdateGlobal as _;
        use policy::{Capability, authorize, ensure_not_denied};
        use settings::ThreadControlPermission;
        init_test(cx);
        let set = |permission: ThreadControlPermission, cx: &mut TestAppContext| {
            cx.update(|cx| {
                settings::SettingsStore::update_global(cx, |store, cx| {
                    store.update_user_settings(cx, |content| {
                        let agent = content.agent.get_or_insert_default();
                        agent.thread_control = Some(ThreadControlMode::ReadWrite);
                        agent.thread_control_permissions =
                            Some(settings::ThreadControlPermissionsContent {
                                archive_thread: Some(permission),
                                ..Default::default()
                            });
                    });
                });
            });
        };
        let run = |cx: &mut TestAppContext| {
            let task = cx.spawn(async move |cx| {
                let outcome = authorize(
                    Capability::ArchiveThread,
                    "archive it".into(),
                    &mut cx.clone(),
                )
                .await;
                let not_denied =
                    ensure_not_denied(Capability::ArchiveThread, &mut cx.clone()).await;
                (outcome, not_denied)
            });
            task
        };

        set(ThreadControlPermission::Ask, cx);
        let (outcome, not_denied) = run(cx).await;
        let error = outcome.unwrap_err();
        assert!(
            error.to_string().contains("no Zed window to ask in"),
            "{error}"
        );
        assert!(not_denied.is_ok(), "ask is not deny");

        set(ThreadControlPermission::Deny, cx);
        let (outcome, not_denied) = run(cx).await;
        assert!(outcome.unwrap_err().to_string().contains("not allowed"));
        assert!(not_denied.unwrap_err().to_string().contains("not allowed"));

        set(ThreadControlPermission::Allow, cx);
        let (outcome, not_denied) = run(cx).await;
        assert!(outcome.is_ok() && not_denied.is_ok());
    }

    #[gpui::test]
    async fn test_the_server_follows_the_setting(cx: &mut TestAppContext) {
        init_test(cx);
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("c.sock");
        let discovery = directory.path().join("control.json");
        cx.update(|cx| {
            claims::init(cx);
            cx.set_global(ControlServer {
                running: None,
                paths: Some((socket.clone(), discovery.clone())),
            });
        });
        let set_mode = |mode: ThreadControlMode, cx: &mut TestAppContext| {
            cx.update(|cx| {
                use gpui::UpdateGlobal as _;
                settings::SettingsStore::update_global(cx, |store, cx| {
                    store.update_user_settings(cx, |content| {
                        content.agent.get_or_insert_default().thread_control = Some(mode);
                    });
                });
                apply_settings(cx);
            });
        };

        // Off by default: nothing listens and nothing is written.
        cx.update(apply_settings);
        assert!(!socket.exists() && !discovery.exists());

        set_mode(ThreadControlMode::ReadOnly, cx);
        assert!(
            socket.exists() && discovery.exists(),
            "turning it on starts the server"
        );
        let first_token = read_discovery(&discovery)["token"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(read_discovery(&discovery)["pid"], std::process::id());

        // The same mode again changes nothing.
        set_mode(ThreadControlMode::ReadOnly, cx);
        assert_eq!(read_discovery(&discovery)["token"], first_token.as_str());

        // A different mode restarts it with a new token.
        set_mode(ThreadControlMode::ReadWrite, cx);
        assert!(socket.exists());
        assert_ne!(read_discovery(&discovery)["token"], first_token.as_str());

        set_mode(ThreadControlMode::Off, cx);
        assert!(
            !socket.exists() && !discovery.exists(),
            "turning it off removes both files"
        );
    }

    #[gpui::test]
    async fn test_an_enormous_request_ends_the_connection(cx: &mut TestAppContext) {
        init_test(cx);
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("c.sock");
        let discovery = directory.path().join("control.json");
        let _server = cx
            .update(|cx| start_server(ThreadControlMode::ReadOnly, socket.clone(), discovery, cx))
            .unwrap();

        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            let mut writer = stream.try_clone().unwrap();
            let big = "x".repeat(MAX_REQUEST_BYTES as usize + 10);
            // The server may hang up part way through; that is the point.
            writeln!(writer, "{big}").ok();
            let mut reply = String::new();
            let read = std::io::BufReader::new(stream).read_line(&mut reply);
            sender.send((read.unwrap_or(0), reply)).unwrap();
        });
        cx.executor().allow_parking();
        let (bytes_read, reply) = loop {
            cx.run_until_parked();
            match receiver.recv_timeout(Duration::from_millis(50)) {
                Ok(result) => break result,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(error) => panic!("client failed: {error}"),
            }
        };
        assert_eq!(
            bytes_read, 0,
            "the server hung up without answering: {reply:?}"
        );
    }

    #[test]
    fn test_with_client_names_the_asker_and_keeps_the_arguments() {
        let named = with_client(
            json!({ "id": "t" }),
            Some("  Claude Desktop  ".to_string()),
            None,
        );
        assert_eq!(named, json!({ "id": "t", "_client": "Claude Desktop" }));

        let unnamed = with_client(Value::Null, None, None);
        assert_eq!(unnamed, json!({ "_client": "an MCP client" }));
        assert_eq!(
            with_client(json!({}), Some("   ".to_string()), None)["_client"],
            "an MCP client"
        );

        // A caller cannot pass itself off as someone else through the arguments.
        let forged = with_client(
            json!({ "_client": "Someone else", "_session": "a session it does not own" }),
            Some("Claude".to_string()),
            None,
        );
        assert_eq!(forged["_client"], "Claude");
        assert_eq!(forged.get("_session"), None);

        let long = with_client(json!({}), Some("x".repeat(500)), None);
        assert_eq!(long["_client"].as_str().unwrap().len(), 60);

        let session = "0123456789abcdef0123456789abcdef".to_string();
        let with_session = with_client(json!({}), None, Some(session.clone()));
        assert_eq!(with_session["_session"], session.as_str());
        let guessable = with_client(json!({}), None, Some("1".to_string()));
        assert_eq!(guessable.get("_session"), None);
    }

    #[test]
    fn test_prompt_text_is_cut_on_a_character_boundary() {
        assert_eq!(truncate_for_prompt("short"), "short");
        let long = "é".repeat(700);
        let cut = truncate_for_prompt(&long);
        assert!(cut.ends_with('…'));
        assert_eq!(cut.chars().count(), 601);
    }

    #[gpui::test]
    async fn test_the_socket_needs_the_token_and_answers_requests(cx: &mut TestAppContext) {
        init_test(cx);
        save_thread("alpha", "/work/app", false, cx);

        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("c.sock");
        let discovery = directory.path().join("control.json");
        let server = cx
            .update(|cx| {
                start_server(
                    ThreadControlMode::ReadOnly,
                    socket.clone(),
                    discovery.clone(),
                    cx,
                )
            })
            .unwrap();

        // Only its owner may read the token or use the socket.
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&discovery).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let discovery_contents: Value =
            serde_json::from_str(&std::fs::read_to_string(&discovery).unwrap()).unwrap();
        let token = discovery_contents["token"].as_str().unwrap().to_string();
        assert_eq!(discovery_contents["socket"], json!(socket));

        let (sender, receiver) = std::sync::mpsc::channel();
        let client_socket = socket.clone();
        std::thread::spawn(move || {
            let stream = std::os::unix::net::UnixStream::connect(client_socket).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = std::io::BufReader::new(stream);
            let mut ask_line = |line: &str| -> Value {
                writeln!(writer, "{line}").unwrap();
                let mut response = String::new();
                reader.read_line(&mut response).unwrap();
                serde_json::from_str(&response).unwrap()
            };
            let bad_token =
                ask_line(&json!({ "token": "wrong", "method": "list_threads" }).to_string());
            let garbage = ask_line("not json");
            let threads =
                ask_line(&json!({ "token": token, "method": "list_threads" }).to_string());
            sender.send((bad_token, garbage, threads)).unwrap();
        });

        cx.executor().allow_parking();
        let (bad_token, garbage, threads) = loop {
            cx.run_until_parked();
            match receiver.recv_timeout(Duration::from_millis(50)) {
                Ok(responses) => break responses,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(error) => panic!("client failed: {error}"),
            }
        };

        assert_eq!(bad_token["ok"], false);
        assert_eq!(bad_token["error"], "invalid token");
        assert_eq!(garbage["ok"], false);
        assert_eq!(threads["ok"], true);
        assert_eq!(threads["result"]["threads"][0]["title"], "alpha");

        drop(server);
        assert!(
            !socket.exists(),
            "the socket is removed when the server stops"
        );
        assert!(!discovery.exists(), "and so is the token file");
    }

    #[test]
    fn test_tokens_match_only_when_equal() {
        assert!(tokens_match("abc123", "abc123"));
        assert!(!tokens_match("abc123", "abc124"));
        assert!(!tokens_match("abc12", "abc123"));
        assert!(!tokens_match("", "abc123"));
    }

    #[test]
    fn test_truncate_keeps_short_text_and_cuts_long_text_on_a_boundary() {
        assert_eq!(truncate("short".to_string()), "short");

        let long = "é".repeat(MAX_ENTRY_CHARS);
        let cut = truncate(long);
        assert!(cut.ends_with("[truncated]"));
        assert!(cut.len() <= MAX_ENTRY_CHARS + "\n[truncated]".len());
    }
}
