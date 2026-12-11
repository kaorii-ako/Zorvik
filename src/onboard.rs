pub fn search(query: &str) -> Result<Vec<(String, u64)>, String> {
    let q = query.replace(' ', "+");
    let url = format!(
        "https://huggingface.co/api/models?search={}&filter=gguf&sort=downloads&direction=-1&limit=20",
        q
    );
    let mut resp = ureq::get(&url).call().map_err(|e| e.to_string())?;
    let v: serde_json::Value = resp.body_mut().read_json().map_err(|e| e.to_string())?;
    let arr = v.as_array().ok_or("bad response")?;
    let mut out = Vec::new();
    for m in arr {
        let id = m
            .get("id")
            .or(m.get("_id"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            continue;
        }
        let downloads = m.get("downloads").and_then(|x| x.as_u64()).unwrap_or(0);
        out.push((id, downloads));
    }
    Ok(out)
}
