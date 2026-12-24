//! Control of a `MediaMTX` server: its addresses, its paths and who may use them.
//!
//! The hub is the only one that talks to the control API. `MediaMTX` asks the
//! hub about every publish and read, and [`AccessRequest::answer`] decides.
mod access;
mod address;
mod client;
mod path;

pub use access::{Access, AccessRequest};
pub use address::{AddressError, control_address, publish_address};
pub use client::{MediaMtxClient, MediaMtxError};
pub use path::{publish_url, stream_id_from_path, stream_path};

/// The user name that goes with every key.
pub const USER: &str = "rch";
