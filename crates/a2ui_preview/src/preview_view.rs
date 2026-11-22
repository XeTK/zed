use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, Styled, Subscription, Task, Window,
};
use language::{Buffer, BufferEvent};
use multi_buffer::MultiBuffer;
use ui::prelude::*;
use workspace::item::Item;
use workspace::{Pane, Workspace};

use crate::error::ProtocolError;
use crate::render_context::{RenderContext, placeholder};
use crate::{Catalog, OpenPreview, OpenPreviewToTheSide, SurfaceStore};

const REPARSE_DEBOUNCE: Duration = Duration::from_millis(100);
const FILE_SUFFIX: &str = ".a2ui.jsonl";
const WAITING_FOR_ROOT: &str = "Waiting for root component…";

pub struct A2uiPreviewView {
    focus_handle: FocusHandle,
    buffer: Entity<Buffer>,
    catalog: Catalog,
    store: SurfaceStore,
    errors: Vec<ProtocolError>,
    _reparse: Task<()>,
    _buffer_subscription: Subscription,
}

impl A2uiPreviewView {
    pub fn new(buffer: Entity<Buffer>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let buffer_subscription = cx.subscribe(
                &buffer,
                |this: &mut Self, _buffer, event: &BufferEvent, cx| {
                    // `Reloaded` covers an agent appending to the file on disk.
                    if matches!(
                        event,
                        BufferEvent::Edited { .. } | BufferEvent::Saved | BufferEvent::Reloaded
                    ) {
                        this.schedule_reparse(cx);
                    }
                },
            );
            let mut this = Self {
                focus_handle: cx.focus_handle(),
                buffer,
                catalog: Catalog::with_all_components(),
                store: SurfaceStore::default(),
                errors: Vec::new(),
                _reparse: Task::ready(()),
                _buffer_subscription: buffer_subscription,
            };
            this.reparse(cx);
            this
        })
    }

    /// Replacing the task drops the previous one, so only the last edit in a burst reparses.
    fn schedule_reparse(&mut self, cx: &mut Context<Self>) {
        self._reparse = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REPARSE_DEBOUNCE).await;
            this.update(cx, |this, cx| this.reparse(cx)).ok();
        });
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        let started = Instant::now();
        let text = self.buffer.read(cx).snapshot().text();
        let mut store = SurfaceStore::default();
        let errors = store.apply_jsonl(&text);
        let component_count: usize = store
            .surfaces()
            .map(|surface| surface.components.len())
            .sum();
        self.store = store;
        self.errors = errors;
        log::debug!(
            "a2ui: reparsed in {:?}: {component_count} components, {} errors",
            started.elapsed(),
            self.errors.len()
        );
        cx.notify();
    }

    pub fn register(workspace: &mut Workspace, _window: &mut Window, _cx: &mut Context<Workspace>) {
        workspace.register_action(|workspace, _: &OpenPreview, window, cx| {
            if let Some(buffer) = resolve_active_a2ui_buffer(workspace, cx) {
                let pane = workspace.active_pane().clone();
                Self::open_preview_in_pane(buffer, pane, window, cx);
            }
        });

        workspace.register_action(|workspace, _: &OpenPreviewToTheSide, window, cx| {
            if let Some(buffer) = resolve_active_a2ui_buffer(workspace, cx) {
                let pane = workspace.active_pane().clone();
                Self::open_preview_to_the_side_of_pane(workspace, buffer, pane, window, cx);
            }
        });
    }

    pub fn open_preview_in_pane(
        buffer: Entity<Buffer>,
        pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        Self::activate_or_add_preview(buffer, pane, true, window, cx);
    }

    pub fn open_preview_to_the_side_of_pane(
        workspace: &mut Workspace,
        buffer: Entity<Buffer>,
        origin_pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let target_pane = workspace.adjacent_pane_of(&origin_pane, window, cx);
        Self::activate_or_add_preview(buffer, target_pane, false, window, cx);
    }

    fn activate_or_add_preview(
        buffer: Entity<Buffer>,
        pane: Entity<Pane>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        match find_existing_preview_item_idx(pane.read(cx), &buffer, cx) {
            Some(existing_view_idx) => pane.update(cx, |pane, cx| {
                pane.activate_item(existing_view_idx, focus, focus, window, cx);
            }),
            None => {
                let view = A2uiPreviewView::new(buffer, cx);
                pane.update(cx, |pane, cx| {
                    pane.add_item(Box::new(view), focus, focus, None, window, cx)
                });
            }
        }
        cx.notify();
    }
}

fn find_existing_preview_item_idx(pane: &Pane, buffer: &Entity<Buffer>, cx: &App) -> Option<usize> {
    pane.items_of_type::<A2uiPreviewView>()
        .find(|view| view.read(cx).buffer.entity_id() == buffer.entity_id())
        .and_then(|view| pane.index_for_item(&view))
}

fn resolve_active_a2ui_buffer(workspace: &Workspace, cx: &App) -> Option<Entity<Buffer>> {
    let multi_buffer = workspace.active_item(cx)?.act_as::<MultiBuffer>(cx)?;
    let buffer = multi_buffer.read(cx).as_singleton()?;
    is_a2ui_file(&buffer, cx).then_some(buffer)
}

pub fn is_a2ui_file(buffer: &Entity<Buffer>, cx: &App) -> bool {
    buffer
        .read(cx)
        .file()
        .is_some_and(|file| file.file_name(cx).ends_with(FILE_SUFFIX))
}

impl Render for A2uiPreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut surfaces: Vec<AnyElement> = self
            .store
            .surfaces()
            .map(|surface| {
                if surface.has_root() {
                    RenderContext::new(surface, &self.catalog).render_root(window, cx)
                } else {
                    placeholder(WAITING_FOR_ROOT, cx)
                }
            })
            .collect();
        if surfaces.is_empty() {
            surfaces.push(placeholder(WAITING_FOR_ROOT, cx));
        }

        v_flex()
            .id("A2uiPreview")
            .key_context("A2uiPreview")
            .track_focus(&self.focus_handle(cx))
            .size_full()
            .bg(cx.theme().colors().editor_background)
            .child(
                v_flex()
                    .id("A2uiPreviewScroll")
                    .size_full()
                    .p_4()
                    .gap_4()
                    .overflow_y_scroll()
                    .children(surfaces),
            )
    }
}

impl Focusable for A2uiPreviewView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<()> for A2uiPreviewView {}

impl Item for A2uiPreviewView {
    type Event = ();

    fn tab_icon(&self, _window: &Window, _cx: &App) -> Option<Icon> {
        Some(Icon::new(IconName::Image))
    }

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.buffer
            .read(cx)
            .file()
            .map(|file| file.file_name(cx).to_string().into())
            .unwrap_or_else(|| "A2UI Preview".into())
    }

    fn telemetry_event_text(&self) -> Option<&'static str> {
        Some("a2ui preview: open")
    }

    fn to_item_events(_event: &Self::Event, _f: &mut dyn FnMut(workspace::item::ItemEvent)) {}
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use gpui::{TestAppContext, WindowHandle, point, px, size};
    use serde_json::json;
    use util::path;
    use workspace::{AppState, MultiWorkspace, OpenOptions, open_paths};

    use super::*;

    const MINIMAL: &str = include_str!("../fixtures/minimal.a2ui.jsonl");
    const FLAKE_REPORT: &str = include_str!("../fixtures/flake-report.a2ui.jsonl");
    const ERRORS: &str = include_str!("../fixtures/errors.a2ui.jsonl");

    fn init_test(cx: &mut TestAppContext) -> Arc<AppState> {
        cx.update(|cx| {
            cx.set_global(db::AppDatabase::test_new());
            let state = AppState::test(cx);
            editor::init(cx);
            crate::init(cx);
            state
        })
    }

    async fn open_workspace_file(
        cx: &mut TestAppContext,
        file_name: &str,
        contents: &str,
    ) -> WindowHandle<MultiWorkspace> {
        let app_state = init_test(cx);
        let fs = app_state.fs.as_fake();
        fs.insert_tree(path!("/dir"), json!({ file_name: contents }))
            .await;
        let file_path = PathBuf::from(path!("/dir")).join(file_name);
        cx.update(|cx| open_paths(&[file_path], app_state.clone(), OpenOptions::default(), cx))
            .await
            .expect("the test file opens");
        cx.update(|cx| {
            cx.windows()
                .first()
                .and_then(|window| window.downcast::<MultiWorkspace>())
        })
        .expect("a workspace window")
    }

    fn preview_views(
        cx: &mut TestAppContext,
        window: WindowHandle<MultiWorkspace>,
    ) -> Vec<Entity<A2uiPreviewView>> {
        window
            .update(cx, |multi_workspace, _, cx| {
                multi_workspace
                    .workspace()
                    .read(cx)
                    .active_pane()
                    .read(cx)
                    .items_of_type::<A2uiPreviewView>()
                    .collect()
            })
            .expect("the window is open")
    }

    fn single_preview(
        cx: &mut TestAppContext,
        window: WindowHandle<MultiWorkspace>,
    ) -> Entity<A2uiPreviewView> {
        let previews = preview_views(cx, window);
        assert_eq!(previews.len(), 1, "expected one preview tab");
        previews[0].clone()
    }

    fn surface_count(preview: &Entity<A2uiPreviewView>, cx: &mut TestAppContext) -> usize {
        preview.read_with(cx, |preview, _| preview.store.surfaces().count())
    }

    #[gpui::test]
    async fn scenario_opening_the_preview_shows_the_surfaces(cx: &mut TestAppContext) {
        let window = open_workspace_file(cx, "minimal.a2ui.jsonl", MINIMAL).await;
        cx.dispatch_action(window.into(), OpenPreview);

        let preview = single_preview(cx, window);
        assert_eq!(surface_count(&preview, cx), 1);
        preview.read_with(cx, |preview, _| {
            assert!(preview.store.has_root("minimal"));
        });
    }

    #[gpui::test]
    async fn scenario_editing_the_file_updates_the_preview_after_a_pause(cx: &mut TestAppContext) {
        let window = open_workspace_file(cx, "minimal.a2ui.jsonl", MINIMAL).await;
        cx.dispatch_action(window.into(), OpenPreview);
        let preview = single_preview(cx, window);
        let buffer = preview.read_with(cx, |preview, _| preview.buffer.clone());

        let second_surface = "{\"version\":\"1.0\",\"createSurface\":{\"surfaceId\":\"second\"}}\n";
        buffer.update(cx, |buffer, cx| {
            buffer.edit([(0..0, second_surface)], None, cx);
        });
        cx.executor().advance_clock(REPARSE_DEBOUNCE / 2);
        cx.run_until_parked();
        assert_eq!(
            surface_count(&preview, cx),
            1,
            "reparse waits for the pause"
        );

        cx.executor().advance_clock(REPARSE_DEBOUNCE);
        cx.run_until_parked();
        assert_eq!(surface_count(&preview, cx), 2);
    }

    #[gpui::test]
    async fn scenario_the_preview_ignores_files_that_are_not_a2ui_files(cx: &mut TestAppContext) {
        let window = open_workspace_file(cx, "notes.md", "# Notes\n").await;
        cx.dispatch_action(window.into(), OpenPreview);
        cx.dispatch_action(window.into(), OpenPreviewToTheSide);
        cx.run_until_parked();

        assert!(preview_views(cx, window).is_empty());
    }

    #[gpui::test]
    async fn scenario_rendering_each_fixture_does_not_panic(cx: &mut TestAppContext) {
        init_test(cx);
        for (text, expected_surfaces) in [(MINIMAL, 1), (FLAKE_REPORT, 1), (ERRORS, 1)] {
            let buffer = cx.new(|cx| Buffer::local(text, cx));
            let preview = cx.update(|cx| A2uiPreviewView::new(buffer, cx));
            assert_eq!(surface_count(&preview, cx), expected_surfaces);

            let visual_cx = cx.add_empty_window();
            visual_cx.draw(point(px(0.), px(0.)), size(px(800.), px(600.)), |_, _| {
                preview.into_any_element()
            });
        }
    }

    #[gpui::test]
    async fn opening_the_preview_twice_reuses_the_existing_tab(cx: &mut TestAppContext) {
        let window = open_workspace_file(cx, "minimal.a2ui.jsonl", MINIMAL).await;
        cx.dispatch_action(window.into(), OpenPreview);
        let preview = single_preview(cx, window);
        let buffer = preview.read_with(cx, |preview, _| preview.buffer.clone());

        window
            .update(cx, |multi_workspace, window, cx| {
                multi_workspace
                    .workspace()
                    .clone()
                    .update(cx, |workspace, cx| {
                        let pane = workspace.active_pane().clone();
                        A2uiPreviewView::open_preview_in_pane(buffer, pane, window, cx);
                    });
            })
            .expect("the window is open");

        assert_eq!(preview_views(cx, window).len(), 1);
    }
}
