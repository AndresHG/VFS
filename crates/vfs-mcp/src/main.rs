//! `vfs-mcp`: the MCP server alone, for development (VFS-54). Users get the same server from
//! the app's executable: `vfs-desktop --mcp [--data-dir <dir>]`.

fn main() {
    std::process::exit(vfs_mcp::run(std::env::args().skip(1)));
}
