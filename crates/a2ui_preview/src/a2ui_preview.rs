//! Renders A2UI (<https://a2ui.org/>) surfaces natively in Zed.
//!
//! Tracking issue: https://gitea.xetk.co.uk/xetk/zed/issues/72

pub mod data_model;
pub mod error;

pub use data_model::DataModel;
pub use error::{ErrorCode, ProtocolError};
