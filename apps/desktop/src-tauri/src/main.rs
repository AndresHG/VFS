// No console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // VFS-54 R12: `--mcp` serves the read-only MCP server on stdin and stdout, with no
    // window, no Tauri and no single-instance check, and exits when its input closes.
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--mcp") {
        std::process::exit(vfs_mcp::run(args));
    }
    vfs_desktop_lib::run()
}
