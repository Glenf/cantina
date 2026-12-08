use std::path::PathBuf;

use cantina_server::http::render_openapi_json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output_path = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("openapi.json"), PathBuf::from);
    let json = render_openapi_json(false)?;
    std::fs::write(&output_path, json)?;
    Ok(())
}
