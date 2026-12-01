//! Git business protocol shared by the isolated view and its native executable.

pub mod protocol;
pub mod conflict;
#[cfg(not(target_arch = "wasm32"))]
pub mod repository;
#[cfg(any(target_arch = "wasm32", test))]
mod guest;

#[cfg(target_arch = "wasm32")]
nanobug_plugin_sdk::export_plugin!(guest::handle);
