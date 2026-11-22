//! Renders A2UI (<https://a2ui.org/>) surfaces natively in Zed.
//!
//! Tracking issue: https://gitea.xetk.co.uk/xetk/zed/issues/72

pub mod binding;
pub mod catalog;
pub mod components;
pub mod data_model;
pub mod error;
pub mod formatting;
pub mod functions;
pub mod protocol;
pub mod render_context;
pub mod surface;

pub use catalog::{Catalog, RenderFn};
pub use data_model::DataModel;
pub use error::{ErrorCode, ProtocolError};
pub use protocol::{ComponentSpec, Envelope, ServerMessage, parse_envelope, parse_jsonl};
pub use render_context::RenderContext;
pub use surface::{Surface, SurfaceStore};
