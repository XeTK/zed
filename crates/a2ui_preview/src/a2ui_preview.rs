//! Renders A2UI (<https://a2ui.org/>) surfaces natively in Zed.
//!
//! Tracking issue: https://gitea.xetk.co.uk/xetk/zed/issues/72

pub mod data_model;
pub mod error;
pub mod protocol;
pub mod surface;

pub use data_model::DataModel;
pub use error::{ErrorCode, ProtocolError};
pub use protocol::{ComponentSpec, Envelope, ServerMessage, parse_envelope, parse_jsonl};
pub use surface::Surface;
