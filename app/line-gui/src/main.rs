//! line4linux GUI: a thin gpui-ce client of `line-daemon` (AGENTS.md, gpui-ce.md §8).

mod app;
mod assets;
mod components;
mod format;
mod icons;
mod strings;
pub mod system;
mod theme;
mod views;

use anyhow::Context as _;
use system::ipc;
use tracing_subscriber::EnvFilter;

fn main() -> anyhow::Result<()> {
    system::images::return_freed_frames();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let socket = line_ipc::socket_path().context("locate the daemon socket")?;
    let bridge = ipc::spawn(socket).context("start the IPC thread")?;
    app::run(bridge);
    Ok(())
}
