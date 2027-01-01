//! Rust backend for Purah Pad (Second Screen companion mod for `totk-pc-recomp`).
//!
//! Modules added phase-by-phase per `docs/rust-rewrite/README.md`:
//! - Phase 1: `config`, `formats`
//! - Phase 2: `save`
//! - Phase 3: `assets`
//! - Phase 4: `memory`
//! - Phase 5: `server`

pub mod assets;
pub mod config;
pub mod formats;
pub mod memory;
pub mod save;
pub mod server;

/// Cache schema version matching Python `config.CACHE_VERSION`.
pub const CACHE_VERSION: u32 = 5;

/// Default local HTTP port matching Python `config.DEFAULT_PORT`.
pub const DEFAULT_PORT: u16 = 8765;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_python_contract() {
        assert_eq!(CACHE_VERSION, 5);
        assert_eq!(DEFAULT_PORT, 8765);
    }
}
