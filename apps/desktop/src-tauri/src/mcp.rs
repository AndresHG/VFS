//! MCP in Ajustes › Avanzado (VFS-56 R9, R11): the switch that lets other AI apps consult VFS,
//! and the configuration to paste into one. The setting is a file in the data folder that the
//! `--mcp` process reads on each tool call (R10); VFS never writes another app's configuration.

use serde::Serialize;
use tauri::{AppHandle, Manager, Runtime};
use vfs_core::api::ApiError;
use vfs_mcp::McpSettings;

fn io_error(e: impl std::fmt::Display) -> ApiError {
    vfs_core::Error::Io(std::io::Error::other(e.to_string())).into()
}

fn data_dir<R: Runtime>(app: &AppHandle<R>) -> Result<std::path::PathBuf, ApiError> {
    app.path().app_local_data_dir().map_err(io_error)
}

/// What «Conectar una aplicación…» shows (R11).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpConnect {
    /// The executable another MCP client starts with `--mcp`; `None` while it runs translocated.
    pub command: Option<String>,
    /// Claude Desktop's configuration for this executable; `None` while it runs translocated.
    pub snippet: Option<String>,
    /// macOS runs the app from a random read-only copy (from Downloads or a disk image): a
    /// path that changes on every launch, so VFS must move to Aplicaciones first.
    pub translocated: bool,
}

/// Whether `exe` is a macOS translocated copy (Gatekeeper path randomization).
fn is_translocated(exe: &str) -> bool {
    cfg!(target_os = "macos") && exe.contains("/AppTranslocation/")
}

#[tauri::command(async)]
pub fn mcp_settings<R: Runtime>(app: AppHandle<R>) -> Result<McpSettings, ApiError> {
    Ok(vfs_mcp::load_settings(&data_dir(&app)?))
}

#[tauri::command(async)]
pub fn mcp_set_allowed<R: Runtime>(
    app: AppHandle<R>,
    allowed: bool,
) -> Result<McpSettings, ApiError> {
    let settings = McpSettings { allowed };
    vfs_mcp::save_settings(&data_dir(&app)?, &settings).map_err(io_error)?;
    Ok(settings)
}

#[tauri::command(async)]
pub fn mcp_connect() -> Result<McpConnect, ApiError> {
    let exe = std::env::current_exe().map_err(io_error)?;
    let exe = exe.to_string_lossy();
    let translocated = is_translocated(&exe);
    Ok(McpConnect {
        command: (!translocated).then(|| exe.to_string()),
        snippet: (!translocated).then(|| vfs_mcp::client_config(&exe)),
        translocated,
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::is_translocated;

    /// VFS-56 R11: a translocated copy asks to move VFS to Aplicaciones; the installed app does not.
    #[test]
    fn a_translocated_copy_is_recognised() {
        assert!(is_translocated(
            "/private/var/folders/x1/abc/T/AppTranslocation/0F3C-1A2B/d/VFS.app/Contents/MacOS/vfs-desktop"
        ));
        assert!(!is_translocated(
            "/Applications/VFS.app/Contents/MacOS/vfs-desktop"
        ));
    }
}
