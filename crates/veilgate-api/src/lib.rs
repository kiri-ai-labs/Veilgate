pub mod dto;
pub mod error;
pub mod extract;
pub mod middleware;
pub mod router;
pub mod routes;
pub mod state;
pub mod static_files;

pub use router::build as app;
pub use state::AppState;
