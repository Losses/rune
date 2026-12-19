//! The `rune-client` command line tool.
//!
//! Its terminal REPL depends on `rustyline`, whose `nix` dependency needs `fork` and `execv`,
//! which tvOS does not provide, so on tvOS the binary only reports that it is unavailable.

#[cfg(not(target_os = "tvos"))]
pub mod api;
#[cfg(not(target_os = "tvos"))]
mod app;
#[cfg(not(target_os = "tvos"))]
pub mod cli;
#[cfg(not(target_os = "tvos"))]
pub mod connection;
#[cfg(not(target_os = "tvos"))]
pub mod editor;
#[cfg(not(target_os = "tvos"))]
pub mod fs;
#[cfg(not(target_os = "tvos"))]
pub mod hints;
#[cfg(not(target_os = "tvos"))]
pub mod repl;
#[cfg(not(target_os = "tvos"))]
pub mod utils;
#[cfg(not(target_os = "tvos"))]
pub mod verify;

#[cfg(not(target_os = "tvos"))]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    app::run().await
}

#[cfg(target_os = "tvos")]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("the rune-client REPL is not available on tvOS")
}
