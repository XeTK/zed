//! Previews of report text that is not in any file, for an agent that should not write
//! into the project.

use std::collections::HashMap;

use anyhow::{Result, bail};
use gpui::{App, Context, Entity, Global, SharedString, WeakEntity, Window};
use language::Buffer;
use workspace::{Pane, Workspace};

use crate::preview_view::{A2uiPreviewView, pane_for_unrequested_preview};

pub const MAX_INLINE_BYTES: usize = 2 * 1024 * 1024;

pub struct InlinePreview {
    /// A tab with this title was already open and was updated.
    pub reused: bool,
    /// Set when the report is a form that can be answered.
    pub form_id: Option<String>,
}

#[derive(Default)]
struct InlinePreviews(HashMap<SharedString, OpenInlinePreview>);

impl Global for InlinePreviews {}

struct OpenInlinePreview {
    view: WeakEntity<A2uiPreviewView>,
    buffer: WeakEntity<Buffer>,
}

/// Shows `text` as a preview tab named `title`, without splitting a pane.
/// Showing the same title again replaces the text of that tab. The project must be local.
/// When the report has a button, only `owner` can read what is sent from it.
pub fn show_inline_preview(
    workspace: &mut Workspace,
    title: &str,
    text: &str,
    owner: Option<&str>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Result<InlinePreview> {
    let title = title.trim();
    if title.is_empty() {
        bail!("a preview needs a title");
    }
    if text.len() > MAX_INLINE_BYTES {
        bail!(
            "the report is {} bytes, over the limit of {MAX_INLINE_BYTES}",
            text.len()
        );
    }
    let title = SharedString::from(title.to_string());

    if let Some((pane, index, view, buffer)) = open_tab(workspace, &title, cx) {
        buffer.update(cx, |buffer, cx| {
            if buffer.text() != text {
                buffer.set_text(text, cx);
            }
        });
        pane.update(cx, |pane, cx| {
            pane.activate_item(index, false, false, window, cx)
        });
        let form_id = view.update(cx, |view, cx| view.present_form(&title, owner, cx));
        return Ok(InlinePreview {
            reused: true,
            form_id,
        });
    }

    let buffer = workspace.project().update(cx, |project, cx| {
        project.create_local_buffer(text, None, false, cx)
    });
    let view = A2uiPreviewView::new(buffer.clone(), cx);
    let form_id = view.update(cx, |view, cx| {
        view.set_title(title.clone());
        view.present_form(&title, owner, cx)
    });
    cx.default_global::<InlinePreviews>().0.insert(
        title,
        OpenInlinePreview {
            view: view.downgrade(),
            buffer: buffer.downgrade(),
        },
    );
    let origin_pane = workspace.active_pane().clone();
    let target_pane = pane_for_unrequested_preview(workspace, origin_pane, cx);
    target_pane.update(cx, |pane, cx| {
        pane.add_item(Box::new(view), false, false, None, window, cx)
    });
    Ok(InlinePreview {
        reused: false,
        form_id,
    })
}

/// The pane, tab index and buffer of the tab already showing `title`.
fn open_tab(
    workspace: &Workspace,
    title: &SharedString,
    cx: &App,
) -> Option<(
    Entity<Pane>,
    usize,
    Entity<A2uiPreviewView>,
    Entity<Buffer>,
)> {
    let open = cx.try_global::<InlinePreviews>()?.0.get(title)?;
    let view = open.view.upgrade()?;
    let buffer = open.buffer.upgrade()?;
    workspace.panes().iter().find_map(|pane| {
        let index = pane.read(cx).index_for_item(&view)?;
        Some((pane.clone(), index, view.clone(), buffer.clone()))
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use gpui::{TestAppContext, WindowHandle};
    use serde_json::json;
    use util::path;
    use workspace::item::Item as _;
    use workspace::{AppState, MultiWorkspace, OpenOptions, open_paths};

    use super::*;

    const MINIMAL: &str = include_str!("../fixtures/minimal.a2ui.jsonl");

    /// A project whose only pane holds a notes file.
    async fn open_project(cx: &mut TestAppContext) -> WindowHandle<MultiWorkspace> {
        let app_state: Arc<AppState> = cx.update(|cx| {
            cx.set_global(db::AppDatabase::test_new());
            let state = AppState::test(cx);
            editor::init(cx);
            crate::init(cx);
            state
        });
        app_state
            .fs
            .as_fake()
            .insert_tree(path!("/dir"), json!({ "notes.md": "# Notes\n" }))
            .await;
        let notes = PathBuf::from(path!("/dir")).join("notes.md");
        cx.update(|cx| open_paths(&[notes], app_state, OpenOptions::default(), cx))
            .await
            .expect("the notes file opens");
        cx.update(|cx| {
            cx.windows()
                .first()
                .and_then(|window| window.downcast::<MultiWorkspace>())
        })
        .expect("a workspace window")
    }

    fn show(
        cx: &mut TestAppContext,
        window: WindowHandle<MultiWorkspace>,
        title: &str,
        text: &str,
    ) -> Result<bool> {
        window
            .update(cx, |multi_workspace, window, cx| {
                multi_workspace.workspace().update(cx, |workspace, cx| {
                    show_inline_preview(workspace, title, text, None, window, cx)
                        .map(|shown| shown.reused)
                })
            })
            .expect("the window is open")
    }

    /// The titles of the preview tabs, and how many panes there are.
    fn previews(
        cx: &mut TestAppContext,
        window: WindowHandle<MultiWorkspace>,
    ) -> (Vec<String>, usize) {
        window
            .update(cx, |multi_workspace, _, cx| {
                let workspace = multi_workspace.workspace().read(cx);
                let titles = workspace
                    .panes()
                    .iter()
                    .flat_map(|pane| pane.read(cx).items_of_type::<A2uiPreviewView>())
                    .map(|view| view.read(cx).tab_content_text(0, cx).to_string())
                    .collect();
                (titles, workspace.panes().len())
            })
            .expect("the window is open")
    }

    fn active_item(
        cx: &mut TestAppContext,
        window: WindowHandle<MultiWorkspace>,
    ) -> Option<gpui::EntityId> {
        window
            .update(cx, |multi_workspace, _, cx| {
                let workspace = multi_workspace.workspace().read(cx);
                let item = workspace.active_pane().read(cx).active_item();
                item.map(|item| item.item_id())
            })
            .expect("the window is open")
    }

    #[gpui::test]
    async fn scenario_inline_content_opens_as_a_preview_tab(cx: &mut TestAppContext) {
        let window = open_project(cx).await;
        let before = active_item(cx, window);

        let reused = show(cx, window, "Weekly", MINIMAL).expect("it shows");

        assert!(!reused);
        assert_eq!(previews(cx, window), (vec!["Weekly".to_string()], 1));
        assert_ne!(
            active_item(cx, window),
            before,
            "the preview is the active tab"
        );
    }

    #[gpui::test]
    async fn scenario_showing_the_same_title_again_updates_its_tab(cx: &mut TestAppContext) {
        let window = open_project(cx).await;
        show(cx, window, "Weekly", "").expect("it shows");

        let reused = show(cx, window, "Weekly", MINIMAL).expect("it shows");

        assert!(reused);
        assert_eq!(previews(cx, window).0, vec!["Weekly".to_string()]);
        let text = window
            .update(cx, |_, _, cx| {
                let open = cx
                    .global::<InlinePreviews>()
                    .0
                    .values()
                    .next()
                    .expect("one tab is open");
                open.buffer
                    .upgrade()
                    .expect("its buffer is alive")
                    .read(cx)
                    .text()
            })
            .expect("the window is open");
        assert_eq!(text, MINIMAL);
    }

    #[gpui::test]
    async fn scenario_a_different_title_opens_a_second_tab_in_the_same_pane(
        cx: &mut TestAppContext,
    ) {
        let window = open_project(cx).await;
        show(cx, window, "Weekly", MINIMAL).expect("it shows");

        show(cx, window, "Daily", MINIMAL).expect("it shows");

        let (mut titles, panes) = previews(cx, window);
        titles.sort();
        assert_eq!(titles, vec!["Daily".to_string(), "Weekly".to_string()]);
        assert_eq!(panes, 1);
    }

    #[gpui::test]
    async fn scenario_a_closed_inline_tab_opens_again(cx: &mut TestAppContext) {
        let window = open_project(cx).await;
        show(cx, window, "Weekly", MINIMAL).expect("it shows");
        window
            .update(cx, |multi_workspace, window, cx| {
                let pane = multi_workspace.workspace().read(cx).active_pane().clone();
                pane.update(cx, |pane, cx| {
                    let ids: Vec<_> = pane
                        .items_of_type::<A2uiPreviewView>()
                        .map(|view| view.entity_id())
                        .collect();
                    for id in ids {
                        pane.remove_item(id, false, false, window, cx);
                    }
                });
            })
            .expect("the window is open");

        let reused = show(cx, window, "Weekly", MINIMAL).expect("it shows");

        assert!(!reused);
        assert_eq!(previews(cx, window).0, vec!["Weekly".to_string()]);
    }

    #[gpui::test]
    async fn scenario_content_over_the_size_limit_is_refused(cx: &mut TestAppContext) {
        let window = open_project(cx).await;
        let too_big = " ".repeat(MAX_INLINE_BYTES + 1);

        let error = show(cx, window, "Weekly", &too_big).expect_err("it is refused");

        assert!(error.to_string().contains("over the limit"));
        assert!(previews(cx, window).0.is_empty());
    }

    #[gpui::test]
    async fn scenario_a_blank_title_is_refused(cx: &mut TestAppContext) {
        let window = open_project(cx).await;

        let error = show(cx, window, "  ", MINIMAL).expect_err("it is refused");

        assert!(error.to_string().contains("needs a title"));
        assert!(previews(cx, window).0.is_empty());
    }
}
