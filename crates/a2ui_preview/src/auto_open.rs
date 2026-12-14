use std::collections::HashSet;
use std::sync::Arc;

use anyhow::Result;
use gpui::{App, AppContext as _, Context, Entity, Task, TaskExt as _, WeakEntity, Window};
use language::Buffer;
use multi_buffer::MultiBuffer;
use project::{Event as ProjectEvent, Project, ProjectPath};
use settings::Settings as _;
use settings::settings_content::A2uiAutoOpen;
use util::rel_path::RelPath;
use workspace::Pane;
use workspace::item::ItemHandle;
use workspace::{Event as WorkspaceEvent, Workspace};
use worktree::PathChange;

use crate::a2ui_preview_settings::A2uiPreviewSettings;
use crate::preview_view::{
    A2uiPreviewView, find_existing_preview, is_a2ui_file, is_report_file_name,
};

const MAX_AUTO_OPENS_PER_UPDATE: usize = 3;

pub fn register(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let project = workspace.project().clone();
    let workspace_handle = cx.entity();
    let session = cx.new(|_| AutoOpenSession::new(workspace_handle.downgrade()));

    // Both subscriptions belong to the workspace, so they and the session they share are
    // dropped with it.
    cx.subscribe_in(&project, window, {
        let session = session.clone();
        move |_, project, event, window, cx| {
            session.update(cx, |session, cx| {
                session.on_project_event(project, event, window, cx)
            });
        }
    })
    .detach();
    cx.subscribe_in(
        &workspace_handle,
        window,
        move |workspace, _, event: &WorkspaceEvent, window, cx| {
            let WorkspaceEvent::ItemAdded { item } = event else {
                return;
            };
            open_preview_of_opened_editor(workspace, &session, item.as_ref(), window, cx);
        },
    )
    .detach();
}

struct AutoOpenSession {
    workspace: WeakEntity<Workspace>,
    /// A path is recorded when its preview auto-opens, and forgotten when the file is
    /// deleted, so the path opens again if the file is created again.
    opened_paths: HashSet<ProjectPath>,
}

impl AutoOpenSession {
    fn new(workspace: WeakEntity<Workspace>) -> Self {
        Self {
            workspace,
            opened_paths: HashSet::new(),
        }
    }

    /// Returns `false` when the path had already auto-opened.
    fn mark_opened(&mut self, project_path: ProjectPath) -> bool {
        self.opened_paths.insert(project_path)
    }

    fn on_project_event(
        &mut self,
        project: &Entity<Project>,
        event: &ProjectEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ProjectEvent::WorktreeUpdatedEntries(worktree_id, changes) = event else {
            return;
        };
        let project_path_of = |path: &Arc<RelPath>| ProjectPath {
            worktree_id: *worktree_id,
            path: path.clone(),
        };
        let removed: HashSet<ProjectPath> = changes
            .iter()
            .filter(|(_, _, change)| *change == PathChange::Removed)
            .map(|(path, _, _)| project_path_of(path))
            .collect();
        let added: HashSet<ProjectPath> = changes
            .iter()
            .filter(|(_, _, change)| *change == PathChange::Added)
            .map(|(path, _, _)| project_path_of(path))
            .collect();
        // A path removed and added in one update was replaced by a rewrite, not deleted,
        // so a preview the user closed stays closed.
        for deleted in removed.difference(&added) {
            self.opened_paths.remove(deleted);
        }

        if A2uiPreviewSettings::get_global(cx).auto_open != A2uiAutoOpen::OnCreate {
            return;
        }
        let Some(worktree) = project.read(cx).worktree_for_id(*worktree_id, cx) else {
            return;
        };
        let snapshot = worktree.read(cx).snapshot();
        let creations: Vec<ProjectPath> = changes
            .iter()
            .filter(|(path, _, change)| {
                *change == PathChange::Added && is_report_file_name(path.as_unix_str())
            })
            .filter(|(_, entry_id, _)| {
                snapshot
                    .entry_for_id(*entry_id)
                    .is_some_and(|entry| entry.is_file())
            })
            .map(|(path, _, _)| project_path_of(path))
            .filter(|project_path| !removed.contains(project_path))
            .filter(|project_path| !self.opened_paths.contains(project_path))
            .collect();

        let (to_open, over_cap) = split_burst(creations, MAX_AUTO_OPENS_PER_UPDATE);
        for project_path in over_cap {
            log::info!(
                "a2ui: not auto-opening {}: more than {MAX_AUTO_OPENS_PER_UPDATE} reports arrived in one update",
                project_path.path.as_unix_str()
            );
        }
        for project_path in to_open {
            log::info!(
                "a2ui: auto-opening the preview of {}",
                project_path.path.as_unix_str()
            );
            self.mark_opened(project_path.clone());
            self.open_in_background(project.clone(), project_path, window, cx);
        }
    }

    /// The buffer is loaded without an editor tab, so the active editor keeps its place.
    fn open_in_background(
        &self,
        project: Entity<Project>,
        project_path: ProjectPath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open_buffer = project.update(cx, |project, cx| project.open_buffer(project_path, cx));
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |_, cx| {
            let buffer = open_buffer.await?;
            workspace.update_in(cx, |workspace, window, cx| {
                let origin_pane = workspace.active_pane().clone();
                open_preview_keeping_focus(workspace, buffer, origin_pane, window, cx);
            })
        })
        .detach_and_log_err(cx);
    }
}

fn open_preview_of_opened_editor(
    workspace: &mut Workspace,
    session: &Entity<AutoOpenSession>,
    item: &dyn ItemHandle,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    if workspace.is_restoring()
        || A2uiPreviewSettings::get_global(cx).auto_open == A2uiAutoOpen::Off
    {
        return;
    }
    let Some(multi_buffer) = item.act_as::<MultiBuffer>(cx) else {
        return;
    };
    let Some(buffer) = multi_buffer.read(cx).as_singleton() else {
        return;
    };
    if !is_a2ui_file(&buffer, cx) {
        return;
    }
    let Some(project_path) = buffer_project_path(&buffer, cx) else {
        return;
    };
    if !session.update(cx, |session, _| session.mark_opened(project_path.clone())) {
        return;
    }
    let Some(origin_pane) = workspace.pane_for_item_id(item.item_id()) else {
        return;
    };
    log::info!(
        "a2ui: auto-opening the preview of {}",
        project_path.path.as_unix_str()
    );
    open_preview_keeping_focus(workspace, buffer, origin_pane, window, cx);
}

/// The preview itself is added without focus, but when there is no pane to the side,
/// `Workspace::split_pane` focuses the pane it creates and has no option not to. Focus is
/// put back in the same update, before the window draws, so no focus change is ever seen.
fn open_preview_keeping_focus(
    workspace: &mut Workspace,
    buffer: Entity<Buffer>,
    origin_pane: Entity<Pane>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let focused = window.focused(cx);
    A2uiPreviewView::open_preview_beside_other_previews(workspace, buffer, origin_pane, window, cx);
    match focused {
        Some(focused) => window.focus(&focused, cx),
        None => window.blur(cx),
    }
}

/// Shows the preview of a project file without moving focus, for a request from outside
/// the editor. Resolves to `true` when a preview of the file was already open and was
/// brought to the front instead of a new tab being added.
pub fn open_preview_for_path(
    workspace: &mut Workspace,
    project_path: ProjectPath,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Task<Result<bool>> {
    let open_buffer = workspace
        .project()
        .update(cx, |project, cx| project.open_buffer(project_path, cx));
    cx.spawn_in(window, async move |workspace, cx| {
        let buffer = open_buffer.await?;
        workspace.update_in(cx, |workspace, window, cx| {
            match find_existing_preview(workspace, &buffer, cx) {
                Some((pane, index)) => {
                    pane.update(cx, |pane, cx| {
                        pane.activate_item(index, false, false, window, cx)
                    });
                    true
                }
                None => {
                    let origin_pane = workspace.active_pane().clone();
                    open_preview_keeping_focus(workspace, buffer, origin_pane, window, cx);
                    false
                }
            }
        })
    })
}

fn buffer_project_path(buffer: &Entity<Buffer>, cx: &App) -> Option<ProjectPath> {
    let buffer = buffer.read(cx);
    let file = buffer.file()?;
    Some(ProjectPath {
        worktree_id: file.worktree_id(cx),
        path: file.path().clone(),
    })
}

/// Splits the new reports of one update into those to open now and those over the cap.
fn split_burst<T>(mut creations: Vec<T>, limit: usize) -> (Vec<T>, Vec<T>) {
    let over_cap = if creations.len() > limit {
        creations.split_off(limit)
    } else {
        Vec::new()
    };
    (creations, over_cap)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use fs::{Fs, RemoveOptions};
    use gpui::{EntityId, Focusable as _, TestAppContext, UpdateGlobal as _, WindowHandle};
    use serde_json::json;
    use settings::settings_content::A2uiAutoOpen;
    use util::path;
    use workspace::{AppState, MultiWorkspace, OpenOptions, open_paths};

    use super::*;

    const MINIMAL: &str = include_str!("../fixtures/minimal.a2ui.jsonl");
    const REPORT: &str = "report.a2ui.jsonl";

    fn init_test(cx: &mut TestAppContext) -> Arc<AppState> {
        cx.update(|cx| {
            cx.set_global(db::AppDatabase::test_new());
            let state = AppState::test(cx);
            editor::init(cx);
            crate::init(cx);
            state
        })
    }

    /// Opens a project that holds only a plain notes file, so new reports come from outside the editor.
    async fn open_project(
        cx: &mut TestAppContext,
    ) -> (Arc<AppState>, WindowHandle<MultiWorkspace>) {
        let app_state = init_test(cx);
        app_state
            .fs
            .as_fake()
            .insert_tree(path!("/dir"), json!({ "notes.md": "# Notes\n" }))
            .await;
        // A single file would be the worktree root, and reports beside it would be outside it.
        cx.update(|cx| {
            open_paths(
                &[PathBuf::from(path!("/dir"))],
                app_state.clone(),
                OpenOptions::default(),
                cx,
            )
        })
        .await
        .expect("the project folder opens");
        let window = cx
            .update(|cx| {
                cx.windows()
                    .first()
                    .and_then(|window| window.downcast::<MultiWorkspace>())
            })
            .expect("a workspace window");
        let notes = PathBuf::from(path!("/dir")).join("notes.md");
        let options = OpenOptions {
            requesting_window: Some(window),
            ..OpenOptions::default()
        };
        cx.update(|cx| open_paths(&[notes], app_state.clone(), options, cx))
            .await
            .expect("the notes file opens");
        settle(cx, &app_state);
        (app_state, window)
    }

    fn set_auto_open(cx: &mut TestAppContext, auto_open: A2uiAutoOpen) {
        cx.update(|cx| {
            settings::SettingsStore::update_global(cx, |store, cx| {
                store.update_user_settings(cx, |content| {
                    content.a2ui_preview.get_or_insert_default().auto_open = Some(auto_open);
                });
            });
        });
    }

    /// FakeFs holds file system events until they are flushed, and the worktree batches
    /// them behind a timer, so both have to run before the observer sees a change.
    fn settle(cx: &mut TestAppContext, app_state: &Arc<AppState>) {
        app_state.fs.as_fake().flush_events(usize::MAX);
        cx.executor().advance_clock(worktree::FS_WATCH_LATENCY * 2);
        cx.run_until_parked();
    }

    fn report_path(name: &str) -> PathBuf {
        PathBuf::from(path!("/dir")).join(name)
    }

    async fn create_report(cx: &mut TestAppContext, app_state: &Arc<AppState>, name: &str) {
        app_state
            .fs
            .as_fake()
            .insert_file(report_path(name), MINIMAL.as_bytes().to_vec())
            .await;
        settle(cx, &app_state);
    }

    fn preview_count(cx: &mut TestAppContext, window: WindowHandle<MultiWorkspace>) -> usize {
        window
            .update(cx, |multi_workspace, _, cx| {
                multi_workspace
                    .workspace()
                    .read(cx)
                    .panes()
                    .iter()
                    .map(|pane| pane.read(cx).items_of_type::<A2uiPreviewView>().count())
                    .sum()
            })
            .expect("the window is open")
    }

    fn active_tab_is_preview(
        cx: &mut TestAppContext,
        window: WindowHandle<MultiWorkspace>,
    ) -> bool {
        window
            .update(cx, |multi_workspace, _, cx| {
                let workspace = multi_workspace.workspace().read(cx);
                workspace
                    .active_pane()
                    .read(cx)
                    .active_item()
                    .is_some_and(|item| item.downcast::<A2uiPreviewView>().is_some())
            })
            .expect("the window is open")
    }

    fn active_ids(
        cx: &mut TestAppContext,
        window: WindowHandle<MultiWorkspace>,
    ) -> (EntityId, Option<EntityId>) {
        window
            .update(cx, |multi_workspace, _, cx| {
                let workspace = multi_workspace.workspace().read(cx);
                let pane = workspace.active_pane();
                (
                    pane.entity_id(),
                    pane.read(cx).active_item().map(|item| item.item_id()),
                )
            })
            .expect("the window is open")
    }

    #[gpui::test]
    async fn scenario_creating_a_report_opens_its_preview(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::OnCreate);

        create_report(cx, &app_state, REPORT).await;

        assert_eq!(preview_count(cx, window), 1);
    }

    #[gpui::test]
    async fn scenario_creating_an_oui_report_opens_its_preview(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::OnCreate);

        create_report(cx, &app_state, "report.oui").await;
        create_report(cx, &app_state, "report.jsonl").await;

        assert_eq!(preview_count(cx, window), 1);
    }

    #[gpui::test]
    async fn scenario_nothing_opens_when_auto_open_is_off(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::Off);

        create_report(cx, &app_state, REPORT).await;

        assert_eq!(preview_count(cx, window), 0);
    }

    #[gpui::test]
    async fn scenario_opening_a_report_opens_its_preview(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::OnOpen);
        create_report(cx, &app_state, REPORT).await;
        assert_eq!(preview_count(cx, window), 0, "on_open ignores creation");

        let options = OpenOptions {
            requesting_window: Some(window),
            ..OpenOptions::default()
        };
        cx.update(|cx| open_paths(&[report_path(REPORT)], app_state.clone(), options, cx))
            .await
            .expect("the report opens");
        settle(cx, &app_state);

        assert_eq!(preview_count(cx, window), 1);
    }

    #[gpui::test]
    async fn scenario_a_second_change_does_not_open_a_second_tab(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::OnCreate);
        create_report(cx, &app_state, REPORT).await;

        app_state
            .fs
            .as_fake()
            .insert_file(report_path(REPORT), MINIMAL.as_bytes().to_vec())
            .await;
        settle(cx, &app_state);

        assert_eq!(preview_count(cx, window), 1);
    }

    #[gpui::test]
    async fn scenario_a_burst_of_reports_opens_at_most_three_previews(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::OnCreate);
        for index in 0..20 {
            app_state
                .fs
                .as_fake()
                .insert_file(
                    report_path(&format!("burst-{index}.a2ui.jsonl")),
                    MINIMAL.as_bytes().to_vec(),
                )
                .await;
        }
        settle(cx, &app_state);

        assert_eq!(preview_count(cx, window), MAX_AUTO_OPENS_PER_UPDATE);
    }

    #[gpui::test]
    async fn scenario_auto_open_shows_the_preview_over_the_editor_tab(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::OnCreate);
        let (pane_before, _) = active_ids(cx, window);

        create_report(cx, &app_state, REPORT).await;

        assert_eq!(preview_count(cx, window), 1);
        assert_eq!(active_ids(cx, window).0, pane_before);
        assert!(active_tab_is_preview(cx, window));
    }

    #[gpui::test]
    async fn scenario_a_closed_preview_stays_closed_until_the_file_is_created_again(
        cx: &mut TestAppContext,
    ) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::OnCreate);
        create_report(cx, &app_state, REPORT).await;
        window
            .update(cx, |multi_workspace, window, cx| {
                let workspace = multi_workspace.workspace().clone();
                workspace.update(cx, |workspace, cx| {
                    for pane in workspace.panes().to_vec() {
                        let previews: Vec<EntityId> = pane
                            .read(cx)
                            .items_of_type::<A2uiPreviewView>()
                            .map(|view| view.entity_id())
                            .collect();
                        for item_id in previews {
                            pane.update(cx, |pane, cx| {
                                pane.remove_item(item_id, false, false, window, cx);
                            });
                        }
                    }
                });
            })
            .expect("the window is open");
        assert_eq!(preview_count(cx, window), 0);

        app_state
            .fs
            .as_fake()
            .insert_file(report_path(REPORT), MINIMAL.as_bytes().to_vec())
            .await;
        settle(cx, &app_state);
        assert_eq!(preview_count(cx, window), 0, "a change is not a new file");

        app_state
            .fs
            .remove_file(&report_path(REPORT), RemoveOptions::default())
            .await
            .expect("the report is deleted");
        settle(cx, &app_state);
        create_report(cx, &app_state, REPORT).await;

        assert_eq!(preview_count(cx, window), 1);
    }

    #[gpui::test]
    async fn scenario_changing_the_setting_applies_without_a_restart(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::Off);
        create_report(cx, &app_state, "first.a2ui.jsonl").await;
        assert_eq!(preview_count(cx, window), 0);

        set_auto_open(cx, A2uiAutoOpen::OnCreate);
        create_report(cx, &app_state, "second.a2ui.jsonl").await;

        assert_eq!(preview_count(cx, window), 1);
    }

    #[gpui::test]
    async fn scenario_reports_in_a_gitignored_folder_are_not_opened(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::OnCreate);
        let fake_fs = app_state.fs.as_fake();
        fake_fs
            .insert_file(report_path(".gitignore"), b"reports/\n".to_vec())
            .await;
        fake_fs
            .create_dir(&report_path("reports"))
            .await
            .expect("the folder is created");
        settle(cx, &app_state);

        create_report(cx, &app_state, "reports/report.a2ui.jsonl").await;

        assert_eq!(preview_count(cx, window), 0);
    }

    fn open_by_path(
        cx: &mut TestAppContext,
        window: WindowHandle<MultiWorkspace>,
        name: &str,
    ) -> Task<Result<bool>> {
        let relative = RelPath::from_unix_str(name)
            .expect("a relative path")
            .into_arc();
        window
            .update(cx, |multi_workspace, window, cx| {
                multi_workspace.workspace().update(cx, |workspace, cx| {
                    let worktree_id = workspace
                        .project()
                        .read(cx)
                        .worktrees(cx)
                        .next()
                        .expect("the project has a worktree")
                        .read(cx)
                        .id();
                    let project_path = ProjectPath {
                        worktree_id,
                        path: relative,
                    };
                    open_preview_for_path(workspace, project_path, window, cx)
                })
            })
            .expect("the window is open")
    }

    #[gpui::test]
    async fn scenario_a_preview_opened_by_path_shows_over_the_editor_tab(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::Off);
        create_report(cx, &app_state, REPORT).await;
        let (pane_before, _) = active_ids(cx, window);

        let reused = open_by_path(cx, window, REPORT).await.expect("it opens");

        assert!(!reused);
        assert_eq!(preview_count(cx, window), 1);
        assert_eq!(active_ids(cx, window).0, pane_before);
        assert!(active_tab_is_preview(cx, window));
    }

    #[gpui::test]
    async fn scenario_opening_a_preview_by_path_again_reuses_its_tab(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::Off);
        create_report(cx, &app_state, REPORT).await;
        open_by_path(cx, window, REPORT).await.expect("it opens");
        let before = active_ids(cx, window);

        let reused = open_by_path(cx, window, REPORT).await.expect("it opens");

        assert!(reused);
        assert_eq!(preview_count(cx, window), 1);
        assert_eq!(active_ids(cx, window), before);
    }

    #[gpui::test]
    async fn scenario_a_second_report_opens_as_a_tab_beside_the_first(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::Off);
        create_report(cx, &app_state, REPORT).await;
        create_report(cx, &app_state, "second.a2ui.jsonl").await;
        open_by_path(cx, window, REPORT).await.expect("it opens");
        // Reading the first preview makes its pane the active one, as an agent's own
        // focus change does in the app.
        window
            .update(cx, |multi_workspace, window, cx| {
                let workspace = multi_workspace.workspace().read(cx);
                let preview_pane = workspace
                    .panes()
                    .iter()
                    .find(|pane| {
                        pane.read(cx)
                            .items_of_type::<A2uiPreviewView>()
                            .next()
                            .is_some()
                    })
                    .expect("the preview has a pane")
                    .clone();
                window.focus(&preview_pane.read(cx).focus_handle(cx), cx);
            })
            .expect("the window is open");
        cx.run_until_parked();

        open_by_path(cx, window, "second.a2ui.jsonl")
            .await
            .expect("it opens");

        let pane_count = window
            .update(cx, |multi_workspace, _, cx| {
                multi_workspace.workspace().read(cx).panes().len()
            })
            .expect("the window is open");
        assert_eq!(pane_count, 1, "both previews share the editor's pane");
        assert_eq!(preview_count(cx, window), 2);
    }

    #[gpui::test]
    async fn scenario_the_first_preview_does_not_split_the_editor_s_pane(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::Off);
        create_report(cx, &app_state, REPORT).await;

        // The only pane already holds notes.md, and no preview exists yet anywhere.
        open_by_path(cx, window, REPORT).await.expect("it opens");

        let pane_count = window
            .update(cx, |multi_workspace, _, cx| {
                multi_workspace.workspace().read(cx).panes().len()
            })
            .expect("the window is open");
        assert_eq!(
            pane_count, 1,
            "the preview joins the editor's pane instead of splitting it"
        );
        assert_eq!(preview_count(cx, window), 1);
    }

    #[gpui::test]
    async fn scenario_a_preview_opens_in_an_empty_editor_pane(cx: &mut TestAppContext) {
        let (app_state, window) = open_project(cx).await;
        set_auto_open(cx, A2uiAutoOpen::Off);
        create_report(cx, &app_state, REPORT).await;
        window
            .update(cx, |multi_workspace, window, cx| {
                let pane = multi_workspace.workspace().read(cx).active_pane().clone();
                pane.update(cx, |pane, cx| {
                    let item_ids: Vec<EntityId> = pane.items().map(|item| item.item_id()).collect();
                    for item_id in item_ids {
                        pane.remove_item(item_id, false, false, window, cx);
                    }
                });
            })
            .expect("the window is open");
        cx.run_until_parked();

        open_by_path(cx, window, REPORT).await.expect("it opens");

        let pane_count = window
            .update(cx, |multi_workspace, _, cx| {
                multi_workspace.workspace().read(cx).panes().len()
            })
            .expect("the window is open");
        assert_eq!(pane_count, 1, "the empty pane takes the preview");
        assert_eq!(preview_count(cx, window), 1);
    }

    #[test]
    fn split_burst_opens_every_report_under_the_cap() {
        let (to_open, over_cap) = split_burst(vec!["a", "b"], 3);

        assert_eq!(to_open, vec!["a", "b"]);
        assert!(over_cap.is_empty());
    }

    #[test]
    fn split_burst_keeps_the_first_reports_up_to_the_cap() {
        let reports: Vec<usize> = (0..20).collect();

        let (to_open, over_cap) = split_burst(reports, MAX_AUTO_OPENS_PER_UPDATE);

        assert_eq!(to_open, vec![0, 1, 2]);
        assert_eq!(over_cap.len(), 17);
        assert_eq!(over_cap.first(), Some(&3));
    }

    #[test]
    fn split_burst_at_exactly_the_cap_opens_all() {
        let (to_open, over_cap) = split_burst(vec![1, 2, 3], 3);

        assert_eq!(to_open.len(), 3);
        assert!(over_cap.is_empty());
    }
}
