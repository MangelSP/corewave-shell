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
    BUILTIN_THEMES, CardStyle, Config, ContextConfig, ModelProfile, ParseIdError,
    PermissionsConfig, ProviderConfig, ProviderId, Role, RoleAssignment, SurfaceMode,
    SystemOneConfig, UiConfig, UiDensity, is_builtin_theme,
};
pub use secret::Secret;

#[cfg(test)]
mod tests;
