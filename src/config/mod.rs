//! Configuration system: global `config.toml` plus per-project overrides.

mod error;
mod model;
pub mod paths;
mod secret;
pub mod store;

pub use error::ConfigError;
#[cfg(test)]
pub use model::McpServerConfig;
pub use model::{
    Config, ContextConfig, ParseIdError, ProviderConfig, ProviderId, Role, RoleAssignment,
};
pub use secret::Secret;

#[cfg(test)]
mod tests;
