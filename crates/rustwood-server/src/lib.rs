pub mod acme;
pub mod api;
pub mod backup;
pub mod connectivity;
pub mod dns_check;
pub mod https;
pub mod imap_import;
pub mod tls_health;

use rustwood_core::{config::Config, rate_limit::AuthLimiter};
use sqlx::AnyPool;

pub use api::router;

#[derive(Clone)]
pub struct AppState {
    pub pool: AnyPool,
    pub config: Config,
    pub auth_limiter: AuthLimiter,
}
