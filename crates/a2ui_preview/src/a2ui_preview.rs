//! Renders A2UI (<https://a2ui.org/>) surfaces natively in Zed.
//!
//! Tracking issue: https://gitea.xetk.co.uk/xetk/zed/issues/72

pub mod a2ui_preview_settings;
mod auto_open;
pub mod binding;
pub mod catalog;
pub mod charts;
pub mod components;
pub mod data_model;
pub mod error;
pub mod form;
pub mod formatting;
pub mod functions;
pub mod inline_preview;
pub mod openui;
pub mod preview_view;
pub mod protocol;
pub mod render_context;
pub mod surface;

use gpui::{App, actions};
use workspace::Workspace;

pub use a2ui_preview_settings::A2uiPreviewSettings;
pub use auto_open::open_preview_for_path;
pub use catalog::{Catalog, RenderFn};
pub use components::workflow_graph::message_sent;
pub use data_model::DataModel;
pub use error::{ErrorCode, ProtocolError};
pub use protocol::{ComponentSpec, Envelope, ServerMessage, parse_envelope, parse_jsonl};
pub use render_context::{ActionEvent, ActionHandler, RenderContext};
pub use surface::{Surface, SurfaceStore};

actions!(
    a2ui,
    [
        /// Opens a preview of the active A2UI file.
        OpenPreview,
        /// Opens a preview of the active A2UI file to the side of the current pane.
        OpenPreviewToTheSide
    ]
);

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, window, cx| {
        let Some(window) = window else {
            return;
        };
        preview_view::A2uiPreviewView::register(workspace, window, cx);
        auto_open::register(workspace, window, cx);
    })
    .detach();
}
