//! Native, operator-pinned Pi SDK trial with a private scripted provider.
//! Never used for user inputs or to admit a worker image to a site.
mod inventory;
use super::*;
use inventory::Installation;
use std::path::Path;
pub fn trial(
    node: &Path,
    sdk: &Path,
    node_sha256: Option<&str>,
    sdk_sha256: Option<&str>,
) -> Result<Value> {
    let installed = Installation::stage(node, sdk)?;
    let mut output = json!({"sdk":"pi@1.12.0","nodeSha256":installed.node,"sdkSha256":installed.sdk,
        "executed":false,"siteQualified":false,"liveModel":false});
    if node_sha256.is_none() && sdk_sha256.is_none() {
        return Ok(output);
    }
    ensure!(
        node_sha256 == Some(&installed.node) && sdk_sha256 == Some(&installed.sdk),
        "installation_pin_mismatch"
    );
    ensure!(cfg!(target_os = "macos"), "missing_macos_process_sandbox");
    let results = native::trial(installed.root.path(), native::Sdk::Pi)?;
    installed.root.close()?;
    output["results"] = results["results"].clone();
    output["repeatReview"] = results["repeatReview"].clone();
    output["measurement"] = results["measurement"].clone();
    output["inventory"] = json!({"runtime":"Node 24","sdk":"1.12.0","stagedBytes":installed.bytes,
        "files":installed.files,"workerSha256":measurement::sha(include_bytes!("worker.mjs"))});
    output["executed"] = json!(true);
    output["cleanup"] = json!("confirmed");
    Ok(output)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    model: String,
    messages: Vec<Value>,
    stream: bool,
    stream_options: Value,
    store: bool,
    max_completion_tokens: u32,
    #[serde(default)]
    tools: Vec<Value>,
}

/// Extract aliases and schemas from the native serialized provider body.
/// Fail closed on hosted tools or unexpected provider options.
pub(crate) fn capture(body: &str) -> Result<Vec<u8>> {
    ensure!(
        body.len() <= 32768 && !body.contains("unapproved-project-instructions"),
        "pi_input_leak"
    );
    let request: Request = serde_json::from_str(body)?;
    ensure!(
        request.model == "code-review"
            && request.stream
            && !request.store
            && request.stream_options == json!({"include_usage":true})
            && request.max_completion_tokens == 256
            && (2..=16).contains(&request.messages.len())
            && request.messages[0]["role"] == "system"
            && request.messages[1]["role"] == "user",
        "pi_provider_options_changed"
    );
    let mut tools = Vec::new();
    for tool in request.tools {
        let name = &tool["function"]["name"];
        let parameters = &tool["function"]["parameters"];
        ensure!(
            name.is_string()
                && tool
                    == json!({"type":"function","function":{
            "name":name,"description":name,"parameters":parameters}}),
            "unexpected_provider_tool"
        );
        tools.push(json!({"name":name,"parameters":parameters}));
    }
    Ok(serde_jcs::to_vec(
        &json!({"model":request.model,"tools":tools}),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn body() -> Value {
        json!({"model":"code-review","messages":[{"role":"system"},{"role":"user"}],
            "stream":true,"stream_options":{"include_usage":true},"store":false,
            "max_completion_tokens":256})
    }

    #[test]
    fn transport_rejects_project_context_and_hosted_tools() -> Result<()> {
        let mut gateway = ScriptedGateway::new("pi@1", true)?;
        let mut request = body();
        gateway.model(&capture(&request.to_string())?)?;
        request["messages"][1]["content"] = json!("unapproved-project-instructions");
        assert!(capture(&request.to_string()).is_err());
        request = body();
        request["tools"] = json!([{"type":"web_search"}]);
        assert!(capture(&request.to_string()).is_err());
        request["tools"] = json!([{"type":"function","function":{
            "name":"load_skill","description":"load_skill","parameters":{}}}]);
        assert!(gateway.model(&capture(&request.to_string())?).is_err());
        request = body();
        request["functions"] = json!([]);
        assert!(capture(&request.to_string()).is_err());
        assert!(capture(&" ".repeat(32769)).is_err());
        assert_eq!(gateway.model_calls(), 1);
        Ok(())
    }

    #[test]
    fn inventory_never_executes_and_pins_transitive_dependencies() -> Result<()> {
        let root = tempfile::tempdir()?;
        let sdk = root.path().join("sdk");
        let node = root.path().join("node");
        std::fs::create_dir_all(sdk.join("node_modules/library"))?;
        std::fs::write(&node, "inert")?;
        std::fs::write(
            sdk.join("package.json"),
            r#"{"name":"@earendil-works/pi-coding-agent","version":"1.12.0"}"#,
        )?;
        let dependency = sdk.join("node_modules/library/module.js");
        std::fs::write(&dependency, "old")?;
        let pins = trial(&node, &sdk, None, None)?;
        assert_eq!(pins["executed"], false);
        assert!(trial(&node, &sdk, pins["nodeSha256"].as_str(), None).is_err());
        std::fs::write(&dependency, "changed")?;
        assert!(
            trial(
                &node,
                &sdk,
                pins["nodeSha256"].as_str(),
                pins["sdkSha256"].as_str()
            )
            .is_err()
        );
        symlink(&node, sdk.join("unapproved"))?;
        assert!(trial(&node, &sdk, None, None).is_err());
        Ok(())
    }
}
