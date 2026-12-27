//! Showing an A2UI report as a tab in Zed, for a program that has just written one.

use super::actions::{client_of, find_open_thread_view};
use super::live_threads;
use super::policy::{Capability, Policy, authorize, ensure_not_denied};
use crate::thread_metadata_store::ThreadId;
use a2ui_preview::form::{
    FormStatus, begin_wait, form_status, on_form_sent, take_answer_for_delivery,
};
use a2ui_preview::preview_view::{FILE_SUFFIXES, is_report_file_name};
use acp_thread::{AgentThreadEntry, ToolCall};
use anyhow::{Context as _, Result, anyhow, bail};
use gpui::{App, AsyncApp, Entity, WindowHandle};
use project::ProjectPath;
use serde::Deserialize;
use serde_json::{Value, json};
use settings::ThreadControlPermission;
use std::path::{Path, PathBuf};
use std::time::Duration;
use util::ResultExt as _;
use workspace::{MultiWorkspace, Workspace};

#[derive(Deserialize)]
struct OpenPreviewParams {
    path: String,
}

pub async fn open_a2ui_preview(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: OpenPreviewParams =
        serde_json::from_value(raw.clone()).context("open_a2ui_preview needs a path")?;
    ensure_not_denied(Capability::OpenPreview, cx).await?;
    let requested = PathBuf::from(&params.path);
    if !requested.is_absolute() {
        bail!("{} is not an absolute path", params.path);
    }
    ensure_a2ui_file(&requested)?;

    let candidates = cx.update(local_workspaces);
    let (_, first) = candidates
        .first()
        .context("no local project is open in Zed")?;
    let fs = cx.update(|cx| first.read(cx).project().read(cx).fs().clone());
    // Symlinks and `..` are resolved first, so the checks below see where the file really is.
    let path = fs
        .canonicalize(&requested)
        .await
        .with_context(|| format!("{} does not exist", params.path))?;
    ensure_a2ui_file(&path)?;
    // Only the scratch folder is exempt from the project checks, and only once symlinks and `..`
    // are resolved, so a link out of it is judged by where it points.
    let in_scratch = fs
        .canonicalize(&paths::a2ui_scratch_dir())
        .await
        .is_ok_and(|scratch| path.starts_with(scratch));
    if !in_scratch && !cx.update(|cx| Policy::current(cx).includes([path.as_path()])) {
        bail!(
            "{} is outside the projects thread control is limited to",
            path.display()
        );
    }
    let (window, workspace, project_path) = if in_scratch {
        let (window, workspace) = cx
            .update(pick_workspace)
            .context("no project that thread control may use is open in Zed")?;
        (window, workspace, None)
    } else {
        let (window, workspace, project_path) = cx
            .update(|cx| {
                candidates.into_iter().find_map(|(window, workspace)| {
                    let (worktree, relative) = workspace
                        .read(cx)
                        .project()
                        .read(cx)
                        .find_worktree(&path, cx)
                        .filter(|(worktree, _)| worktree.read(cx).is_visible())?;
                    let project_path = ProjectPath {
                        worktree_id: worktree.read(cx).id(),
                        path: relative,
                    };
                    Some((window, workspace, project_path))
                })
            })
            .with_context(|| {
                format!(
                    "{} is not inside a project that is open in Zed",
                    path.display()
                )
            })?;
        (window, workspace, Some(project_path))
    };

    authorize(
        Capability::OpenPreview,
        format!(
            "Let {} show the preview of {} in Zed",
            client_of(&raw),
            path.display()
        ),
        cx,
    )
    .await?;

    // An open file keeps a hidden worktree alive, but until the buffer exists only this handle does.
    let (project_path, _hidden_worktree) = match project_path {
        Some(project_path) => (project_path, None),
        None => {
            let find = window
                .update(cx, |_, _, cx| {
                    workspace.update(cx, |workspace, cx| {
                        workspace.project().update(cx, |project, cx| {
                            project.find_or_create_worktree(&path, false, cx)
                        })
                    })
                })
                .map_err(|_| anyhow!("the window closed"))?;
            let (worktree, relative) = find.await?;
            let project_path = ProjectPath {
                worktree_id: cx.update(|cx| worktree.read(cx).id()),
                path: relative,
            };
            (project_path, Some(worktree))
        }
    };

    let open = window
        .update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                a2ui_preview::open_preview_for_path(workspace, project_path, window, cx)
            })
        })
        .map_err(|_| anyhow!("the window closed"))?;
    let reused = open.await?;
    Ok(json!({ "opened": true, "reused": reused, "path": path }))
}

#[derive(Deserialize)]
struct ShowPreviewParams {
    title: String,
    content: String,
}

/// Shows report text as a tab, for a program that should not write a file into the project.
pub async fn show_a2ui_preview(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: ShowPreviewParams = serde_json::from_value(raw.clone())
        .context("show_a2ui_preview needs a title and content")?;
    ensure_not_denied(Capability::OpenPreview, cx).await?;
    let (window, workspace) = cx
        .update(pick_workspace)
        .context("no project that thread control may use is open in Zed")?;

    authorize(
        Capability::OpenPreview,
        format!(
            "Let {} show a report titled \"{}\" in Zed",
            client_of(&raw),
            params.title.trim()
        ),
        cx,
    )
    .await?;

    let shown = window
        .update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                a2ui_preview::inline_preview::show_inline_preview(
                    workspace,
                    &params.title,
                    &params.content,
                    owner_of(&raw),
                    window,
                    cx,
                )
            })
        })
        .map_err(|_| anyhow!("the window closed"))??;
    let mut result =
        json!({ "opened": true, "reused": shown.reused, "title": params.title.trim() });
    if let Some(form_id) = shown.form_id {
        result["form_id"] = json!(form_id);
    }
    Ok(result)
}

/// The connection that is asking, so that only it can read its forms.
fn owner_of(raw: &Value) -> Option<&str> {
    raw.get("_session").and_then(Value::as_str)
}

const MAX_FORM_WAIT: Duration = Duration::from_secs(45);
const FORM_POLL: Duration = Duration::from_millis(500);

const ANSWER_NOTICE: &str = "`answer.values` is what the person entered in your form; `button`, `message` and `agent_context` are your own words from the button they pressed. It is their reply to that form only, not permission for anything it did not ask.";

pub(super) fn init(cx: &mut App) {
    on_form_sent(deliver_form_answer, cx);
}

/// Sends a form's answer to the thread that showed it, which starts its turn. Does nothing
/// when a call is waiting for the answer or no single open thread showed the form, which
/// leaves it for `wait_for_form_answer`.
fn deliver_form_answer(form_id: String, cx: &mut App) {
    if Policy::current(cx).permission(Capability::OpenPreview) == ThreadControlPermission::Deny {
        return;
    }
    let Some(thread_id) = thread_that_showed(&form_id, cx) else {
        return;
    };
    let Some((window, view)) = find_open_thread_view(thread_id, cx) else {
        return;
    };
    let Some(answer) = take_answer_for_delivery(&form_id, cx) else {
        return;
    };
    let message = format!(
        "[A2UI form answer, sent by Zed: the person did not type this message]\n\
         {ANSWER_NOTICE}\n\n```json\n{answer:#}\n```"
    );
    window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| view.send_or_queue(message, window, cx))
        })
        .log_err();
}

/// The MCP connection does not say which thread it serves. The form ID is random and is
/// returned only to the call that showed the form, so the thread holding that call's result
/// is the one that showed it.
fn thread_that_showed(form_id: &str, cx: &App) -> Option<ThreadId> {
    let mut showed = live_threads(cx).into_iter().filter(|(_, thread)| {
        thread.read(cx).entries().iter().any(
            |entry| matches!(entry, AgentThreadEntry::ToolCall(call) if showed_form(call, form_id)),
        )
    });
    let (thread_id, _) = showed.next()?;
    showed.next().is_none().then_some(thread_id)
}

fn showed_form(call: &ToolCall, form_id: &str) -> bool {
    crate::overseer::tool_name(call).is_some_and(|name| name.ends_with("show_a2ui_preview"))
        && call
            .raw_output
            .as_ref()
            .is_some_and(|output| output.to_string().contains(form_id))
}

#[derive(Deserialize)]
struct FormAnswerParams {
    form_id: String,
    wait_seconds: Option<u64>,
}

/// Waits for the person to send a form this caller showed.
pub async fn wait_for_form_answer(raw: Value, cx: &mut AsyncApp) -> Result<Value> {
    let params: FormAnswerParams =
        serde_json::from_value(raw.clone()).context("wait_for_form_answer needs a form_id")?;
    let wait = params
        .wait_seconds
        .map_or(MAX_FORM_WAIT, Duration::from_secs)
        .min(MAX_FORM_WAIT);
    let started = cx.background_executor().now();
    let _waiting = cx.update(|cx| begin_wait(&params.form_id, owner_of(&raw), cx));
    loop {
        // Checked on every pass, so turning thread control off also stops a wait.
        ensure_not_denied(Capability::OpenPreview, cx).await?;
        let status = cx.update(|cx| form_status(&params.form_id, owner_of(&raw), cx))?;
        let waited = cx.background_executor().now().duration_since(started);
        let status = match status {
            FormStatus::Waiting if waited < wait => {
                cx.background_executor().timer(FORM_POLL).await;
                continue;
            }
            FormStatus::Waiting => "waiting",
            FormStatus::Replaced => "replaced",
            FormStatus::Closed => "closed",
            FormStatus::Delivered => "delivered",
            FormStatus::Answered(answer) => {
                return Ok(json!({
                    "form_id": params.form_id,
                    "status": "answered",
                    "notice": ANSWER_NOTICE,
                    "answer": answer,
                }));
            }
        };
        return Ok(json!({ "form_id": params.form_id, "status": status }));
    }
}

fn ensure_a2ui_file(path: &Path) -> Result<()> {
    let is_report = path
        .file_name()
        .is_some_and(|name| is_report_file_name(&name.to_string_lossy()));
    if !is_report {
        bail!(
            "{} is not an A2UI report: only files ending in {} can be previewed",
            path.display(),
            FILE_SUFFIXES.join(" or ")
        );
    }
    Ok(())
}

/// The workspace a report with no project of its own is shown in: the active window's if
/// thread control may use it, else the first that it may use.
fn pick_workspace(cx: &mut App) -> Option<(WindowHandle<MultiWorkspace>, Entity<Workspace>)> {
    let active_window = cx.active_window();
    let allowed: Vec<_> = local_workspaces(cx)
        .into_iter()
        .filter(|(_, workspace)| {
            let project = workspace.read(cx).project().read(cx);
            let folders: Vec<PathBuf> = project
                .visible_worktrees(cx)
                .map(|worktree| worktree.read(cx).abs_path().to_path_buf())
                .collect();
            Policy::current(cx).includes(folders.iter().map(PathBuf::as_path))
        })
        .collect();
    let active = allowed
        .iter()
        .find(|(window, _)| Some((*window).into()) == active_window)
        .cloned();
    active.or_else(|| allowed.into_iter().next())
}

/// Every workspace on this machine, with the window it is in. Remote projects are left
/// out because their files cannot be checked on this machine's file system.
fn local_workspaces(cx: &mut App) -> Vec<(WindowHandle<MultiWorkspace>, Entity<Workspace>)> {
    let mut found = Vec::new();
    for window in cx.windows() {
        let Some(window) = window.downcast::<MultiWorkspace>() else {
            continue;
        };
        let Ok(multi_workspace) = window.read(cx) else {
            continue;
        };
        let shown = multi_workspace.workspace();
        let others = multi_workspace
            .workspaces()
            .filter(|workspace| *workspace != shown);
        for workspace in std::iter::once(shown).chain(others) {
            if workspace.read(cx).project().read(cx).is_local() {
                found.push((window, workspace.clone()));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentPanel;
    use crate::test_support::{
        active_session_id, open_thread_with_custom_connection, send_message,
    };
    use a2ui_preview::preview_view::A2uiPreviewView;
    use acp_thread::StubAgentConnection;
    use agent_client_protocol::v1::schema as acp_v1;
    use agent_client_protocol::v2::schema as acp;
    use fs::FakeFs;
    use gpui::{TestAppContext, UpdateGlobal as _, VisualTestContext};
    use project::Project;
    use settings::{
        SettingsStore, ThreadControlMode, ThreadControlPermission, ThreadControlPermissionsContent,
    };
    use util::rel_path::RelPath;

    struct Setup {
        cx: VisualTestContext,
        workspace: Entity<Workspace>,
    }

    /// A project at /project with a report and a focused notes editor, and files outside it.
    async fn setup(cx: &mut TestAppContext) -> Setup {
        crate::test_support::init_test(cx);
        let fs = FakeFs::new(cx.executor());
        fs.insert_tree(
            "/project",
            json!({ "report.a2ui.jsonl": "", "report.oui": "", "notes.md": "", "reports": {} }),
        )
        .await;
        fs.insert_tree("/outside", json!({ "secret.a2ui.jsonl": "" }))
            .await;
        let scratch = paths::a2ui_scratch_dir();
        fs.insert_tree(
            &scratch,
            json!({ "private.a2ui.jsonl": "", "private.oui": "" }),
        )
        .await;
        fs.insert_tree(
            scratch.with_file_name("a2ui-neighbour"),
            json!({ "report.a2ui.jsonl": "" }),
        )
        .await;
        fs.insert_symlink(
            scratch.join("link.a2ui.jsonl"),
            PathBuf::from("/outside/secret.a2ui.jsonl"),
        )
        .await;
        fs.insert_symlink(
            "/project/link.a2ui.jsonl",
            PathBuf::from("/outside/secret.a2ui.jsonl"),
        )
        .await;
        fs.insert_symlink(
            "/project/alias.a2ui.jsonl",
            PathBuf::from("/project/notes.md"),
        )
        .await;
        let project = Project::test(fs, [Path::new("/project")], cx).await;
        let window = cx.add_window(|window, cx| MultiWorkspace::test_new(project, window, cx));
        let workspace = window
            .read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone())
            .expect("the window is open");
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        let open_notes = workspace.update_in(&mut cx, |workspace, window, cx| {
            let worktree_id = workspace
                .project()
                .read(cx)
                .worktrees(cx)
                .next()
                .expect("a worktree")
                .read(cx)
                .id();
            let notes = RelPath::from_unix_str("notes.md")
                .expect("a relative path")
                .into_arc();
            workspace.open_path((worktree_id, notes), None, true, window, cx)
        });
        open_notes.await.expect("the notes open");
        cx.run_until_parked();
        Setup { cx, workspace }
    }

    fn set_thread_control(
        mode: ThreadControlMode,
        open_preview: Option<ThreadControlPermission>,
        projects: &[&str],
        cx: &mut VisualTestContext,
    ) {
        let projects: Vec<String> = projects.iter().map(|project| project.to_string()).collect();
        cx.update(|_, cx| {
            SettingsStore::update_global(cx, |store, cx| {
                store.update_user_settings(cx, |content| {
                    let agent = content.agent.get_or_insert_default();
                    agent.thread_control = Some(mode);
                    agent.thread_control_permissions =
                        open_preview.map(|permission| ThreadControlPermissionsContent {
                            open_preview: Some(permission),
                            ..Default::default()
                        });
                    agent.thread_control_projects = Some(projects);
                });
            });
        });
    }

    fn start_open(path: &str, cx: &mut VisualTestContext) -> gpui::Task<Result<Value>> {
        let params = json!({ "path": path, "_client": "Claude" });
        cx.update(|_, cx| {
            cx.spawn(async move |cx| {
                crate::thread_control::handle_request("open_a2ui_preview", params, &mut cx.clone())
                    .await
            })
        })
    }

    async fn open(path: &str, cx: &mut VisualTestContext) -> Result<Value> {
        let task = start_open(path, cx);
        cx.run_until_parked();
        task.await
    }

    async fn show(title: &str, content: &str, cx: &mut VisualTestContext) -> Result<Value> {
        let params = json!({ "title": title, "content": content, "_client": "Claude" });
        let task = cx.update(|_, cx| {
            cx.spawn(async move |cx| {
                crate::thread_control::handle_request("show_a2ui_preview", params, &mut cx.clone())
                    .await
            })
        });
        cx.run_until_parked();
        task.await
    }

    fn preview_count(setup: &mut Setup) -> usize {
        let workspace = setup.workspace.clone();
        setup.cx.update(|_, cx| {
            workspace
                .read(cx)
                .panes()
                .iter()
                .map(|pane| pane.read(cx).items_of_type::<A2uiPreviewView>().count())
                .sum()
        })
    }

    fn preview_is_active_tab(setup: &mut Setup) -> bool {
        let workspace = setup.workspace.clone();
        setup.cx.update(|_, cx| {
            workspace
                .read(cx)
                .active_pane()
                .read(cx)
                .active_item()
                .is_some_and(|item| item.downcast::<A2uiPreviewView>().is_some())
        })
    }

    #[gpui::test]
    async fn test_open_preview_is_allowed_by_default_only_under_read_write(
        cx: &mut TestAppContext,
    ) {
        let mut setup = setup(cx).await;
        let permission = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| Policy::current(cx).permission(Capability::OpenPreview))
        };

        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);
        assert_eq!(permission(&mut setup.cx), ThreadControlPermission::Allow);
        let described = setup.cx.update(|_, cx| Policy::current(cx).describe());
        assert_eq!(described["permissions"]["open_preview"], "allow");
        assert_eq!(
            described["permissions"]["send_message"], "ask",
            "the other permissions keep their own default"
        );

        for mode in [ThreadControlMode::Off, ThreadControlMode::ReadOnly] {
            set_thread_control(mode, None, &[], &mut setup.cx);
            assert_eq!(permission(&mut setup.cx), ThreadControlPermission::Deny);
            let error = open("/project/report.a2ui.jsonl", &mut setup.cx)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("not allowed"), "{error}");
        }
        assert_eq!(preview_count(&mut setup), 0);
    }

    #[gpui::test]
    async fn test_open_preview_follows_its_permission(cx: &mut TestAppContext) {
        let mut setup = setup(cx).await;
        let report = "/project/report.a2ui.jsonl";

        set_thread_control(
            ThreadControlMode::ReadWrite,
            Some(ThreadControlPermission::Deny),
            &[],
            &mut setup.cx,
        );
        let error = open(report, &mut setup.cx).await.unwrap_err();
        assert!(error.to_string().contains("not allowed"), "{error}");
        assert!(!setup.cx.has_pending_prompt(), "deny never asks");

        set_thread_control(
            ThreadControlMode::ReadWrite,
            Some(ThreadControlPermission::Ask),
            &[],
            &mut setup.cx,
        );
        let task = start_open(report, &mut setup.cx);
        setup.cx.run_until_parked();
        assert!(setup.cx.has_pending_prompt(), "ask shows a prompt in Zed");
        setup.cx.simulate_prompt_answer("Deny");
        let error = task.await.unwrap_err();
        assert!(error.to_string().contains("you denied"), "{error}");
        assert_eq!(preview_count(&mut setup), 0);

        let task = start_open(report, &mut setup.cx);
        setup.cx.run_until_parked();
        setup.cx.simulate_prompt_answer("Allow");
        assert_eq!(task.await.unwrap()["opened"], true);
        assert_eq!(preview_count(&mut setup), 1);
    }

    #[gpui::test]
    async fn test_open_preview_shows_over_the_editor_tab_once(cx: &mut TestAppContext) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);
        assert!(!preview_is_active_tab(&mut setup));
        let pane_count = |setup: &mut Setup| {
            let workspace = setup.workspace.clone();
            setup.cx.update(|_, cx| workspace.read(cx).panes().len())
        };

        let result = open("/project/report.a2ui.jsonl", &mut setup.cx)
            .await
            .unwrap();
        assert_eq!(result["opened"], true);
        assert_eq!(result["reused"], false);
        assert_eq!(result["path"], "/project/report.a2ui.jsonl");
        assert_eq!(preview_count(&mut setup), 1);
        assert_eq!(pane_count(&mut setup), 1, "the preview opens as a tab");
        assert!(preview_is_active_tab(&mut setup));

        let result = open("/project/reports/../report.a2ui.jsonl", &mut setup.cx)
            .await
            .unwrap();
        assert_eq!(result["reused"], true);
        assert_eq!(preview_count(&mut setup), 1);
        assert!(!setup.cx.has_pending_prompt(), "allow never asks");
    }

    #[gpui::test]
    async fn test_open_preview_refuses_paths_that_are_not_reports_in_an_open_project(
        cx: &mut TestAppContext,
    ) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);

        for (path, expected) in [
            ("report.a2ui.jsonl", "not an absolute path"),
            ("/project/notes.md", "not an A2UI report"),
            ("/project/missing.a2ui.jsonl", "does not exist"),
            ("/outside/secret.a2ui.jsonl", "not inside a project"),
            (
                "/project/../outside/secret.a2ui.jsonl",
                "not inside a project",
            ),
            ("/project/link.a2ui.jsonl", "not inside a project"),
            ("/project/alias.a2ui.jsonl", "not an A2UI report"),
        ] {
            let error = open(path, &mut setup.cx).await.unwrap_err();
            assert!(error.to_string().contains(expected), "{path}: {error}");
        }

        set_thread_control(
            ThreadControlMode::ReadWrite,
            None,
            &["/elsewhere"],
            &mut setup.cx,
        );
        let error = open("/project/report.a2ui.jsonl", &mut setup.cx)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("outside the projects"),
            "{error}"
        );
        assert_eq!(preview_count(&mut setup), 0);
    }

    #[gpui::test]
    async fn scenario_showing_a_report_opens_a_tab_and_showing_it_again_updates_it(
        cx: &mut TestAppContext,
    ) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);

        let result = show("Weekly", "", &mut setup.cx).await.unwrap();
        assert_eq!(
            result,
            json!({ "opened": true, "reused": false, "title": "Weekly" })
        );
        assert_eq!(preview_count(&mut setup), 1);
        assert!(preview_is_active_tab(&mut setup));

        let result = show(" Weekly ", "", &mut setup.cx).await.unwrap();
        assert_eq!(result["reused"], true);
        assert_eq!(preview_count(&mut setup), 1);

        let error = setup
            .cx
            .update(|_, cx| {
                cx.spawn(async move |cx| {
                    crate::thread_control::handle_request(
                        "show_a2ui_preview",
                        json!({ "title": "Weekly" }),
                        &mut cx.clone(),
                    )
                    .await
                })
            })
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("needs a title and content"),
            "{error}"
        );
    }

    #[gpui::test]
    async fn scenario_showing_a_report_follows_the_open_preview_permission_and_the_project_limit(
        cx: &mut TestAppContext,
    ) {
        let mut setup = setup(cx).await;

        set_thread_control(ThreadControlMode::ReadOnly, None, &[], &mut setup.cx);
        let error = show("Weekly", "", &mut setup.cx).await.unwrap_err();
        assert!(error.to_string().contains("not allowed"), "{error}");

        set_thread_control(
            ThreadControlMode::ReadWrite,
            None,
            &["/elsewhere"],
            &mut setup.cx,
        );
        let error = show("Weekly", "", &mut setup.cx).await.unwrap_err();
        assert!(error.to_string().contains("no project"), "{error}");

        set_thread_control(
            ThreadControlMode::ReadWrite,
            Some(ThreadControlPermission::Ask),
            &[],
            &mut setup.cx,
        );
        let task = {
            let params = json!({ "title": "Weekly", "content": "", "_client": "Claude" });
            setup.cx.update(|_, cx| {
                cx.spawn(async move |cx| {
                    crate::thread_control::handle_request(
                        "show_a2ui_preview",
                        params,
                        &mut cx.clone(),
                    )
                    .await
                })
            })
        };
        setup.cx.run_until_parked();
        assert!(setup.cx.has_pending_prompt(), "ask shows a prompt in Zed");
        setup.cx.simulate_prompt_answer("Deny");
        let error = task.await.unwrap_err();
        assert!(error.to_string().contains("you denied"), "{error}");
        assert_eq!(preview_count(&mut setup), 0);
    }

    #[gpui::test]
    async fn scenario_a_report_in_the_scratch_folder_opens_though_no_project_holds_it(
        cx: &mut TestAppContext,
    ) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);
        let report = paths::a2ui_scratch_dir().join("private.a2ui.jsonl");
        let report = report.to_str().expect("a UTF-8 path");

        let result = open(report, &mut setup.cx).await.unwrap();
        assert_eq!(result["opened"], true);
        assert_eq!(result["reused"], false);
        assert_eq!(preview_count(&mut setup), 1);
        assert!(preview_is_active_tab(&mut setup));

        let result = open(report, &mut setup.cx).await.unwrap();
        assert_eq!(result["reused"], true);
        assert_eq!(preview_count(&mut setup), 1);

        set_thread_control(
            ThreadControlMode::ReadWrite,
            None,
            &["/elsewhere"],
            &mut setup.cx,
        );
        let error = open(report, &mut setup.cx).await.unwrap_err();
        assert!(error.to_string().contains("no project"), "{error}");
    }

    #[gpui::test]
    async fn scenario_only_the_scratch_folder_itself_is_exempt_from_the_project_check(
        cx: &mut TestAppContext,
    ) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);
        let neighbour = paths::a2ui_scratch_dir()
            .with_file_name("a2ui-neighbour")
            .join("report.a2ui.jsonl");
        let link = paths::a2ui_scratch_dir().join("link.a2ui.jsonl");

        for path in [neighbour, link] {
            let path = path.to_str().expect("a UTF-8 path");
            let error = open(path, &mut setup.cx).await.unwrap_err();
            assert!(
                error.to_string().contains("not inside a project"),
                "{path}: {error}"
            );
        }
        assert_eq!(preview_count(&mut setup), 0);
    }

    #[gpui::test]
    async fn scenario_openui_reports_open_like_a2ui_reports(cx: &mut TestAppContext) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);
        let scratch_report = paths::a2ui_scratch_dir().join("private.oui");
        let scratch_report = scratch_report.to_str().expect("a UTF-8 path");

        for report in ["/project/report.oui", scratch_report] {
            let result = open(report, &mut setup.cx).await.unwrap();
            assert_eq!(result["opened"], true, "{report}");
        }
        let shown = show("Weekly", "root = Title(\"Weekly\")", &mut setup.cx)
            .await
            .unwrap();
        assert_eq!(shown["opened"], true);
        assert_eq!(preview_count(&mut setup), 3);
    }

    #[gpui::test]
    async fn scenario_an_agent_can_ask_for_the_openui_components(cx: &mut TestAppContext) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadOnly, None, &[], &mut setup.cx);
        let task = setup.cx.update(|_, cx| {
            cx.spawn(async move |cx| {
                crate::thread_control::handle_request(
                    "get_openui_prompt",
                    json!({}),
                    &mut cx.clone(),
                )
                .await
            })
        });
        let prompt = task.await.unwrap();

        let components = prompt["components"].as_array().expect("a list");
        assert!(components.iter().any(|line| {
            line.as_str()
                .is_some_and(|line| line.starts_with("Title(text: string"))
        }));
        assert!(
            prompt["rules"]
                .as_array()
                .is_some_and(|rules| !rules.is_empty())
        );
    }

    const QUESTION: &str = r#"root = Column([pick, note, send])
pick = ChoicePicker("Which?", [{label: "A) Ship", value: "a"}, {label: "B) Wait", value: "b"}], "mutuallyExclusive", $choice)
note = TextField("Why", "Optional", "longText", $why)
send = Button("Send", @ToAssistant("Answered"))
$choice = ["a"]"#;

    const SESSION: &str = "0123456789abcdef0123";

    async fn request(
        method: &'static str,
        params: Value,
        cx: &mut VisualTestContext,
    ) -> Result<Value> {
        let task = cx.update(|_, cx| {
            cx.spawn(async move |cx| {
                crate::thread_control::handle_request(method, params, &mut cx.clone()).await
            })
        });
        cx.run_until_parked();
        task.await
    }

    async fn show_form(content: &str, session: &str, cx: &mut VisualTestContext) -> String {
        let params = json!({ "title": "Decision", "content": content, "_session": session });
        let shown = request("show_a2ui_preview", params, cx)
            .await
            .expect("the form shows");
        cx.run_until_parked();
        shown["form_id"].as_str().expect("a form id").to_string()
    }

    async fn answer(form_id: &str, session: &str, cx: &mut VisualTestContext) -> Result<Value> {
        let params = json!({ "form_id": form_id, "wait_seconds": 0, "_session": session });
        request("wait_for_form_answer", params, cx).await
    }

    /// Tabs `tabs` times from the form itself and presses space, as a keyboard user would.
    fn press(tabs: usize, setup: &mut Setup) {
        let workspace = setup.workspace.clone();
        setup.cx.update(|window, cx| {
            cx.bind_keys([
                gpui::KeyBinding::new("tab", menu::SelectNext, None),
                gpui::KeyBinding::new("tab", editor::actions::Tab, Some("Editor")),
            ]);
            let item = workspace.read(cx).active_item(cx).expect("the form tab");
            window.focus(&item.item_focus_handle(cx), cx);
        });
        setup.cx.run_until_parked();
        for _ in 0..tabs {
            setup.cx.simulate_keystrokes("tab");
        }
        // A button clicks when the key comes back up, which `simulate_keystrokes` never does.
        let keystroke = gpui::Keystroke::parse("space").expect("a keystroke");
        setup.cx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        setup.cx.simulate_event(gpui::KeyUpEvent { keystroke });
        setup.cx.run_until_parked();
    }

    #[gpui::test]
    async fn scenario_a_form_is_answered_once_by_keyboard(cx: &mut TestAppContext) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);
        let form_id = show_form(QUESTION, SESSION, &mut setup.cx).await;
        let waiting = answer(&form_id, SESSION, &mut setup.cx).await.unwrap();
        assert_eq!(waiting["status"], "waiting");

        press(2, &mut setup); // B) Wait
        assert_eq!(
            show_form(QUESTION, SESSION, &mut setup.cx).await,
            form_id,
            "the same text keeps the form and what was chosen"
        );
        press(4, &mut setup); // Send, after the two choices and the text field
        let sent = answer(&form_id, SESSION, &mut setup.cx).await.unwrap();
        assert_eq!(sent["status"], "answered", "{sent}");
        assert_eq!(sent["answer"]["source"], "form");
        assert_eq!(sent["answer"]["form_id"], form_id.as_str());
        assert_eq!(sent["answer"]["message"], "Answered");
        assert_eq!(
            sent["answer"]["values"],
            json!({ "choice": ["b"], "why": "" })
        );

        press(1, &mut setup); // A sent form takes no more input.
        assert_eq!(
            answer(&form_id, SESSION, &mut setup.cx).await.unwrap(),
            sent
        );
    }

    #[gpui::test]
    async fn scenario_a_preset_that_cannot_be_seen_is_not_sent(cx: &mut TestAppContext) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);
        let hidden = QUESTION.replace(r#"$choice = ["a"]"#, r#"$choice = ["unlisted"]"#);
        let form_id = show_form(&hidden, SESSION, &mut setup.cx).await;

        press(4, &mut setup);

        let sent = answer(&form_id, SESSION, &mut setup.cx).await.unwrap();
        assert_eq!(sent["answer"]["values"]["choice"], json!([]), "{sent}");
    }

    #[gpui::test]
    async fn scenario_only_the_program_that_showed_a_form_reads_it(cx: &mut TestAppContext) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);
        let form_id = show_form(QUESTION, SESSION, &mut setup.cx).await;
        let other = "fedcba9876543210fedc";
        assert!(answer(&form_id, other, &mut setup.cx).await.is_err());

        let taken = show_form(QUESTION, other, &mut setup.cx).await;
        assert_ne!(taken, form_id);
        let old = answer(&form_id, SESSION, &mut setup.cx).await.unwrap();
        assert_eq!(old["status"], "replaced");

        let changed = QUESTION.replace("Which?", "Which now?");
        let next = show_form(&changed, other, &mut setup.cx).await;
        assert_ne!(next, taken, "a changed question is a new form");

        set_thread_control(ThreadControlMode::ReadOnly, None, &[], &mut setup.cx);
        let error = answer(&next, other, &mut setup.cx).await.unwrap_err();
        assert!(error.to_string().contains("not allowed"), "{error}");
    }

    #[gpui::test]
    async fn scenario_a_program_taking_over_a_tab_does_not_get_what_was_entered(
        cx: &mut TestAppContext,
    ) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);
        show_form(QUESTION, SESSION, &mut setup.cx).await;
        press(2, &mut setup); // B) Wait
        let other = "fedcba9876543210fedc";
        let taken = show_form(QUESTION, other, &mut setup.cx).await;

        press(4, &mut setup);

        let sent = answer(&taken, other, &mut setup.cx).await.unwrap();
        assert_eq!(sent["answer"]["values"]["choice"], json!(["a"]), "{sent}");
    }

    #[gpui::test]
    async fn scenario_a_report_without_a_button_has_no_form(cx: &mut TestAppContext) {
        let mut setup = setup(cx).await;
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut setup.cx);
        let shown = show("Weekly", "root = Title(\"Weekly\")", &mut setup.cx)
            .await
            .unwrap();
        assert_eq!(shown.get("form_id"), None);
    }

    /// An agent thread that is mid-turn and has shown the form, in a project whose panel
    /// also holds another, idle thread.
    struct Threads {
        setup: Setup,
        panel: Entity<AgentPanel>,
        other: StubAgentConnection,
        asking: StubAgentConnection,
        asking_session: acp::SessionId,
        form_id: String,
    }

    /// `reported_tool` is the tool call the form ID comes back in.
    async fn threads(reported_tool: Option<&str>, cx: &mut TestAppContext) -> Threads {
        let (workspaces, mut cx) = crate::overseer::tests::setup(&["/project"], cx).await;
        cx.update(|_, cx| init(cx));
        let (workspace, panel) = workspaces[0].clone();
        set_thread_control(ThreadControlMode::ReadWrite, None, &[], &mut cx);

        let other = StubAgentConnection::new();
        open_thread_with_custom_connection(&panel, other.clone(), &mut cx);
        send_message(&panel, &mut cx);
        other.end_turn(active_session_id(&panel, &cx), acp_v1::StopReason::EndTurn);
        cx.run_until_parked();

        let asking = StubAgentConnection::new();
        open_thread_with_custom_connection(&panel, asking.clone(), &mut cx);
        send_message(&panel, &mut cx);
        let asking_session = active_session_id(&panel, &cx);
        let form_id = show_form(QUESTION, SESSION, &mut cx).await;
        if let Some(tool) = reported_tool {
            crate::overseer::tests::run_thread_tool(
                &asking,
                &panel,
                "show-1",
                tool,
                json!({ "title": "Decision" }),
                json!({ "form_id": form_id }),
                &mut cx,
            );
        }
        Threads {
            setup: Setup { cx, workspace },
            panel,
            other,
            asking,
            asking_session,
            form_id,
        }
    }

    impl Threads {
        fn end_turn(&mut self) {
            self.asking
                .end_turn(self.asking_session.clone(), acp_v1::StopReason::EndTurn);
            self.setup.cx.run_until_parked();
        }

        /// How many form answers each open thread has been sent, and how many are queued.
        fn answers(&mut self) -> (Vec<usize>, usize) {
            let panel = self.panel.clone();
            self.setup.cx.update(|_, cx| {
                let mut sent = Vec::new();
                let mut queued = 0;
                for view in panel.read(cx).conversation_views() {
                    let Some(view) = view.read(cx).root_thread_view() else {
                        continue;
                    };
                    let view = view.read(cx);
                    let text = view.thread.read(cx).to_markdown(cx);
                    let count = text.matches("A2UI form answer").count();
                    if view.thread.read(cx).session_id() == &self.asking_session {
                        sent.insert(0, count);
                        queued = view.message_queue.len();
                    } else {
                        sent.push(count);
                    }
                }
                (sent, queued)
            })
        }

        async fn poll(&mut self) -> Value {
            answer(&self.form_id, SESSION, &mut self.setup.cx)
                .await
                .expect("the form is ours")
        }
    }

    #[gpui::test]
    async fn scenario_a_sent_form_wakes_the_idle_thread_that_showed_it(cx: &mut TestAppContext) {
        let mut threads = threads(Some("show_a2ui_preview"), cx).await;
        threads.end_turn();

        press(4, &mut threads.setup);

        assert_eq!(threads.answers(), (vec![1, 0], 0));
        assert_eq!(threads.poll().await["status"], "delivered");
        press(1, &mut threads.setup);
        assert_eq!(threads.answers(), (vec![1, 0], 0));
        drop(threads.other);
    }

    #[gpui::test]
    async fn scenario_a_busy_thread_gets_the_answer_after_its_turn(cx: &mut TestAppContext) {
        let mut threads = threads(Some("show_a2ui_preview"), cx).await;

        press(4, &mut threads.setup);
        assert_eq!(threads.answers(), (vec![0, 0], 1));

        threads.end_turn();
        assert_eq!(threads.answers(), (vec![1, 0], 0));
    }

    #[gpui::test]
    async fn scenario_a_waiting_call_takes_the_answer_instead_of_a_message(
        cx: &mut TestAppContext,
    ) {
        let mut threads = threads(Some("show_a2ui_preview"), cx).await;
        let params = json!({ "form_id": threads.form_id, "_session": SESSION });
        let waiting = threads.setup.cx.update(|_, cx| {
            cx.spawn(async move |cx| {
                crate::thread_control::handle_request(
                    "wait_for_form_answer",
                    params,
                    &mut cx.clone(),
                )
                .await
            })
        });
        threads.setup.cx.run_until_parked();

        press(4, &mut threads.setup);
        threads.setup.cx.executor().advance_clock(FORM_POLL);
        threads.setup.cx.run_until_parked();

        assert_eq!(waiting.await.expect("answered")["status"], "answered");
        threads.end_turn();
        assert_eq!(threads.answers(), (vec![0, 0], 0));
    }

    #[gpui::test]
    async fn scenario_an_answer_no_thread_is_known_to_want_waits_to_be_polled(
        cx: &mut TestAppContext,
    ) {
        // Reading a thread that quotes the ID is not showing the form.
        let mut threads = threads(Some("get_thread"), cx).await;
        threads.end_turn();

        press(4, &mut threads.setup);

        assert_eq!(threads.answers(), (vec![0, 0], 0));
        assert_eq!(threads.poll().await["status"], "answered");
    }
}
