//! Desktop and CLI must give agents the same read-only stdio command.
pub fn client_config(exe: &std::path::Path, meeting: Option<&str>) -> Result<String, &'static str> {
    let exe = exe.to_str().ok_or("Invalid executable path")?;
    let mut args = vec!["mcp".to_owned()];
    if let Some(id) = meeting {
        if id.trim().is_empty() {
            return Err("missing meeting ID");
        }
        args.push(format!("--meeting={id}"));
    }
    let config = serde_json::json!({
        "mcpServers": { "sonaleaf": { "command": exe, "args": args } }
    });
    Ok(format!("{config:#}"))
}
