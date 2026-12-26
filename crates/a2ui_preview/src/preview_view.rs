use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, Role, Styled, Subscription, Task, Window,
};
use language::{Buffer, BufferEvent};
use multi_buffer::MultiBuffer;
use ui::{Disclosure, prelude::*};
use workspace::item::Item;
use workspace::{Pane, Workspace};

use crate::error::{ErrorCode, ProtocolError};
use crate::form::{self, Form, Signature};
use crate::render_context::{ActionHandler, RenderContext, placeholder};
use crate::{Catalog, OpenPreview, OpenPreviewToTheSide, SurfaceStore, openui};

const REPARSE_DEBOUNCE: Duration = Duration::from_millis(100);
/// A2UI JSONL first, then OpenUI Lang.
pub const FILE_SUFFIXES: [&str; 2] = [".a2ui.jsonl", crate::openui::FILE_SUFFIX];
const WAITING_FOR_ROOT: &str = "Waiting for root component…";
const MAX_LISTED_ERRORS: usize = 50;

pub struct A2uiPreviewView {
    focus_handle: FocusHandle,
    buffer: Entity<Buffer>,
    catalog: Catalog,
    store: SurfaceStore,
    errors: Vec<ProtocolError>,
    errors_expanded: bool,
    warned_codes: HashSet<ErrorCode>,
    action_handler: Option<ActionHandler>,
    title: Option<SharedString>,
    form: Entity<Form>,
    signature: Signature,
    _form_observation: Subscription,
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
            let form = cx.new(|_| Form::default());
            let form_observation = cx.observe(&form, |_, _, cx| cx.notify());
            let mut this = Self {
                form,
                signature: Signature::default(),
                _form_observation: form_observation,
                focus_handle: cx.focus_handle(),
                buffer,
                catalog: Catalog::with_all_components(),
                store: SurfaceStore::default(),
                errors: Vec::new(),
                errors_expanded: false,
                warned_codes: HashSet::new(),
                action_handler: None,
                title: None,
                _reparse: Task::ready(()),
                _buffer_subscription: buffer_subscription,
            };
            this.reparse(cx);
            this
        })
    }

    /// Names the tab of a preview that has no file to take its name from.
    pub fn set_title(&mut self, title: SharedString) {
        self.title = Some(title);
    }

    /// For a report an agent showed: lets `owner` read what the person sends from it.
    /// Returns the form's ID, or `None` when the report has no button to send with.
    pub(crate) fn present_form(
        &mut self,
        title: &str,
        owner: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        // Not waiting for the debounce, so the ID belongs to the text just shown.
        self.reparse(cx);
        // Without an owner anyone without one could read the answer.
        if owner.is_none() || !form::has_button(&self.store) {
            return None;
        }
        let view = cx.weak_entity();
        let form_id = self
            .form
            .update(cx, |form, cx| form.present(title, owner, view, cx));
        cx.notify();
        Some(form_id)
    }

    /// Makes components with an `action` clickable. Only for surfaces Zed generates itself,
    /// never for file previews (decision 0009).
    pub fn set_action_handler(
        &mut self,
        action_handler: Option<ActionHandler>,
        cx: &mut Context<Self>,
    ) {
        self.action_handler = action_handler;
        cx.notify();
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
        let buffer = self.buffer.read(cx);
        let text = buffer.snapshot().text();
        let is_openui = match buffer.file() {
            Some(file) => file.file_name(cx).ends_with(openui::FILE_SUFFIX),
            None => openui::looks_like_openui(&text),
        };
        let (store, errors) = if is_openui {
            let (surface, errors) = openui::parse_report(&text);
            (SurfaceStore::from(surface), errors)
        } else {
            let mut store = SurfaceStore::default();
            let errors = store.apply_jsonl(&text);
            (store, errors)
        };
        let component_count: usize = store
            .surfaces()
            .map(|surface| surface.components.len())
            .sum();
        let signature = Signature::of(&store);
        if signature != self.signature {
            let kept = self.signature.unchanged_text_fields(&signature);
            self.form.update(cx, |form, cx| form.reset(&kept, cx));
            self.signature = signature;
        }
        self.store = store;
        self.errors = errors;
        log::debug!(
            "a2ui: reparsed in {:?}: {component_count} components, {} errors",
            started.elapsed(),
            self.errors.len()
        );
        cx.notify();
    }

    fn warn_about_new_error_codes(&mut self, errors: &[ProtocolError]) {
        for error in errors {
            if self.warned_codes.insert(error.code) {
                log::warn!(
                    "a2ui: {} first seen: {}",
                    error.code.as_str(),
                    error.message
                );
            }
        }
    }

    fn render_error_strip(&self, errors: &[ProtocolError], cx: &mut Context<Self>) -> AnyElement {
        let (lines, hidden_count) = error_lines(errors);
        let count_label = if errors.len() == 1 {
            "1 error".to_string()
        } else {
            format!("{} errors", errors.len())
        };
        let toggle = Disclosure::new("A2uiPreviewErrorsToggle", self.errors_expanded).on_click(
            cx.listener(|this, _event, _window, cx| {
                this.errors_expanded = !this.errors_expanded;
                cx.notify();
            }),
        );

        v_flex()
            .p_2()
            .gap_1()
            .rounded_sm()
            .bg(cx.theme().status().error_background)
            .child(
                h_flex().gap_2().child(toggle).child(
                    Label::new(count_label)
                        .size(LabelSize::Small)
                        .color(Color::Error),
                ),
            )
            .when(self.errors_expanded, |this| {
                this.children(
                    lines
                        .into_iter()
                        .map(|line| Label::new(line).size(LabelSize::Small)),
                )
                .when(hidden_count > 0, |this| {
                    this.child(
                        Label::new(format!("and {hidden_count} more"))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                })
            })
            .into_any_element()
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

    /// For previews nobody asked for, such as auto-open and agents. This never splits the
    /// window: a pane that already shows a preview gets a tab beside it, and otherwise the
    /// preview joins the origin pane itself. Only the explicit "Open Preview to the Side"
    /// command splits a pane on purpose.
    pub(crate) fn open_preview_beside_other_previews(
        workspace: &mut Workspace,
        buffer: Entity<Buffer>,
        origin_pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let target_pane = pane_for_unrequested_preview(workspace, origin_pane, cx);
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

/// A pane that already shows a preview, or else `origin_pane`.
pub(crate) fn pane_for_unrequested_preview(
    workspace: &Workspace,
    origin_pane: Entity<Pane>,
    cx: &App,
) -> Entity<Pane> {
    workspace
        .panes()
        .iter()
        .find(|pane| {
            pane.read(cx)
                .items_of_type::<A2uiPreviewView>()
                .next()
                .is_some()
        })
        .cloned()
        .unwrap_or(origin_pane)
}

/// The pane and tab index of a preview of `buffer` anywhere in the workspace.
pub(crate) fn find_existing_preview(
    workspace: &Workspace,
    buffer: &Entity<Buffer>,
    cx: &App,
) -> Option<(Entity<Pane>, usize)> {
    workspace.panes().iter().find_map(|pane| {
        find_existing_preview_item_idx(pane.read(cx), buffer, cx).map(|index| (pane.clone(), index))
    })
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
        .is_some_and(|file| is_report_file_name(file.file_name(cx)))
}

pub fn is_report_file_name(name: &str) -> bool {
    FILE_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
}

/// The first `MAX_LISTED_ERRORS` lines, and how many errors did not fit.
fn error_lines(errors: &[ProtocolError]) -> (Vec<String>, usize) {
    let lines = errors
        .iter()
        .take(MAX_LISTED_ERRORS)
        .map(format_error)
        .collect();
    (lines, errors.len().saturating_sub(MAX_LISTED_ERRORS))
}

fn format_error(error: &ProtocolError) -> String {
    match error.line {
        Some(line) => format!("line {line}: {} {}", error.code.as_str(), error.message),
        None => format!("{} {}", error.code.as_str(), error.message),
    }
}

impl Render for A2uiPreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut surfaces: Vec<AnyElement> = Vec::new();
        let mut errors = self.errors.clone();
        self.form.update(cx, |form, _| form.begin_frame());
        self.form.read(cx).apply_to(&mut self.store);
        for surface in self.store.surfaces() {
            if surface.has_root() {
                let mut render_context = RenderContext::new(surface, &self.catalog)
                    .with_action_handler(self.action_handler.clone())
                    .with_form(self.form.clone());
                surfaces.push(render_context.render_root(window, cx));
                errors.extend(render_context.take_errors());
            } else {
                surfaces.push(placeholder(WAITING_FOR_ROOT, cx));
            }
        }
        if surfaces.is_empty() {
            surfaces.push(placeholder(WAITING_FOR_ROOT, cx));
        }
        self.warn_about_new_error_codes(&errors);
        let status = self.form.read(cx).status().map(|(text, sent)| {
            let colors = cx.theme().status();
            div()
                .id("A2uiFormStatus")
                .role(Role::Status)
                .aria_label(SharedString::from(text.clone()))
                .px_4()
                .py_2()
                .bg(if sent {
                    colors.success_background
                } else {
                    colors.info_background
                })
                .child(Label::new(text))
        });
        let error_strip = (!errors.is_empty()).then(|| self.render_error_strip(&errors, cx));

        v_flex()
            .id("A2uiPreview")
            .key_context("A2uiPreview")
            .track_focus(&self.focus_handle(cx))
            .size_full()
            .bg(cx.theme().colors().editor_background)
            // Tab and Shift-Tab move between the controls of a form. A multi-line field would
            // otherwise indent instead, and keep the keyboard.
            .capture_action(cx.listener(|_, _: &editor::actions::Tab, window, cx| {
                window.focus_next(cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|_, _: &editor::actions::Backtab, window, cx| {
                window.focus_prev(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|_, _: &menu::SelectNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &menu::SelectPrevious, window, cx| window.focus_prev(cx)))
            .children(status)
            .children(error_strip)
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
        self.title
            .clone()
            .or_else(|| {
                self.buffer
                    .read(cx)
                    .file()
                    .map(|file| file.file_name(cx).to_string().into())
            })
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
    const WORKFLOW: &str = include_str!("../fixtures/workflow.a2ui.jsonl");
    const MINIMAL_OPENUI: &str = include_str!("../fixtures/minimal.oui");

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
        for (text, expected_surfaces) in [
            (MINIMAL, 1),
            (FLAKE_REPORT, 1),
            (ERRORS, 1),
            (WORKFLOW, 1),
            (MINIMAL_OPENUI, 1),
        ] {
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
    async fn scenario_an_oui_file_opens_in_the_preview(cx: &mut TestAppContext) {
        let window = open_workspace_file(cx, "minimal.oui", MINIMAL_OPENUI).await;
        cx.dispatch_action(window.into(), OpenPreview);

        let preview = single_preview(cx, window);
        preview.read_with(cx, |preview, _| {
            assert!(preview.store.has_root(openui::SURFACE_ID));
            assert_eq!(preview.errors, []);
        });
    }

    #[gpui::test]
    async fn scenario_text_without_a_file_is_read_as_openui_unless_it_starts_with_a_brace(
        cx: &mut TestAppContext,
    ) {
        init_test(cx);
        for (text, openui_root) in [(MINIMAL_OPENUI, true), (MINIMAL, false)] {
            let buffer = cx.new(|cx| Buffer::local(text, cx));
            let preview = cx.update(|cx| A2uiPreviewView::new(buffer, cx));
            preview.read_with(cx, |preview, _| {
                assert_eq!(preview.store.has_root(openui::SURFACE_ID), openui_root);
                assert_eq!(preview.errors, []);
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

    #[test]
    fn error_lines_lists_every_error_under_the_cap() {
        let errors = vec![
            ProtocolError::new(ErrorCode::ParseError, "bad json").at_line(2),
            ProtocolError::new(ErrorCode::UnknownComponent, "Mystery"),
        ];

        let (lines, hidden_count) = error_lines(&errors);

        assert_eq!(
            lines,
            vec!["line 2: PARSE_ERROR bad json", "UNKNOWN_COMPONENT Mystery"]
        );
        assert_eq!(hidden_count, 0);
    }

    #[test]
    fn error_lines_caps_the_list_and_counts_the_rest() {
        let errors: Vec<ProtocolError> = (0..MAX_LISTED_ERRORS + 10)
            .map(|index| ProtocolError::new(ErrorCode::ExpressionError, format!("error {index}")))
            .collect();

        let (lines, hidden_count) = error_lines(&errors);

        assert_eq!(lines.len(), MAX_LISTED_ERRORS);
        assert_eq!(hidden_count, 10);
    }

    #[gpui::test]
    async fn scenario_errors_are_listed_in_a_collapsible_strip(cx: &mut TestAppContext) {
        init_test(cx);
        let buffer = cx.new(|cx| Buffer::local(ERRORS, cx));
        let preview = cx.update(|cx| A2uiPreviewView::new(buffer, cx));
        let visual_cx = cx.add_empty_window();
        visual_cx.draw(point(px(0.), px(0.)), size(px(800.), px(600.)), |_, _| {
            preview.clone().into_any_element()
        });

        preview.read_with(cx, |preview, _| {
            assert!(
                preview
                    .errors
                    .iter()
                    .any(|error| error.code == ErrorCode::ParseError && error.line == Some(2))
            );
            assert!(preview.errors.iter().any(|error| {
                error.code == ErrorCode::UnsupportedVersion && error.line == Some(3)
            }));
            assert!(!preview.errors_expanded);
            assert!(preview.warned_codes.contains(&ErrorCode::ParseError));
        });
    }
}
