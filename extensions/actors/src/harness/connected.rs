//! Stateless connected review tools. The coordinator authorizes the call
//! against the live assignment and supplies the pinned snapshot, catalog and
//! previous patch. Only the JSON-RPC response may cross the worker boundary.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    files: BTreeMap<String, String>,
    editable: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    skills: BTreeMap<String, String>,
}

impl Catalog {
    pub(crate) fn discovery(&self, id: u64) -> Value {
        let tools = self
            .tools
            .iter()
            .map(|tool| json!({"name":tool.name, "inputSchema":tool.input_schema}))
            .collect::<Vec<_>>();
        json!({"jsonrpc":"2.0","id":id,"result":{"resultType":"complete","tools":tools}})
    }
}

const REFERENCE: &str = "docs/reference.txt";

impl Snapshot {
    // The operator enrolls plain text. Requests can only narrow this set,
    // never provide bodies, local directories, arguments or installation hooks.
    pub(crate) fn select(&self, names: &[String]) -> Result<Self> {
        let mut selected = self.clone();
        selected.skills.retain(|name, _| names.contains(name));
        ensure!(selected.skills.len() == names.len(), "unavailable_skills");
        Ok(selected)
    }

    pub(crate) fn skill_pins(&self) -> Result<BTreeMap<String, String>> {
        self.skills
            .iter()
            .map(|(name, text)| Ok((name.clone(), digest(text)?)))
            .collect()
    }

    // The reviewed catalog and request cover every byte the model can see.
    // The Git connector and offline recipe receive only the two project files.
    pub(crate) fn repository_snapshot(mut self) -> Self {
        self.skills.clear();
        if self.files.len() == 3 {
            self.files.remove(REFERENCE);
        }
        self
    }

    pub(crate) fn into_files(self) -> BTreeMap<String, String> {
        self.repository_snapshot().files
    }

    pub(crate) fn digest(&self) -> Result<String> {
        ensure!(
            (self.files.len() == 2
                || (self.files.len() == 3 && self.files.contains_key(REFERENCE)))
                && self.editable != REFERENCE
                && self.files.contains_key(&self.editable),
            "invalid_review_snapshot"
        );
        for (path, content) in &self.files {
            validate_path(path)?;
            ensure!(
                !content.contains('\0') && serde_json::to_vec(content)?.len() <= 4096,
                "invalid_review_file"
            );
        }
        if !self.skills.is_empty() {
            Tool::load_skill(self.skills.keys().cloned().collect())?;
            for body in self.skills.values() {
                ensure!(
                    !body.trim().is_empty()
                        && serde_json::to_vec(body)?.len() <= 2048
                        && !body
                            .chars()
                            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r')),
                    "invalid_skill_text"
                );
            }
        }
        digest(self)
    }

    pub(crate) fn catalog(&self, binding: &Binding, tools: &[String]) -> Result<Catalog> {
        self.digest()?;
        let mut limits = BTreeMap::new();
        let mut load = false;
        for name in tools {
            let (paths, recipes) = match name.as_str() {
                "load_skill" if !load => {
                    load = true;
                    continue;
                }
                "read_file" => (Some(self.files.keys().cloned().collect()), None),
                "propose_patch" => (Some(vec![self.editable.clone()]), None),
                "request_test" => (None, Some(vec!["rust-test@3".into()])),
                _ => anyhow::bail!("unapproved_tool"),
            };
            ensure!(
                limits
                    .insert(name.clone(), Bounds { paths, recipes })
                    .is_none(),
                "duplicate_tool"
            );
        }
        let mut catalog = Catalog::new(binding, 19, "code-review", &limits)?;
        if load {
            catalog
                .tools
                .push(Tool::load_skill(self.skills.keys().cloned().collect())?);
        } else {
            ensure!(self.skills.is_empty(), "unrequested_skills");
        }
        Ok(catalog)
    }

    pub(crate) fn mcp(
        &self,
        binding: &Binding,
        catalog: &Catalog,
        prior_patch: Option<&Value>,
        request: &Value,
    ) -> Result<Value> {
        let names: Vec<_> = catalog.tools.iter().map(|tool| tool.name.clone()).collect();
        ensure!(
            self.catalog(binding, &names)? == *catalog,
            "catalog_changed"
        );
        let id = request["id"]
            .as_u64()
            .filter(|id| *id > 0)
            .context("invalid_rpc_id")?;
        let params = &request["params"];
        ensure!(
            request["jsonrpc"] == "2.0"
                && request.as_object().is_some_and(|fields| fields.len() == 4),
            "invalid_rpc"
        );
        if request["method"] == "tools/list" && *params == json!({}) {
            return Ok(json!({"response":catalog.discovery(id)}));
        }
        ensure!(
            request["method"] == "tools/call"
                && params.as_object().is_some_and(|fields| fields.len() == 2),
            "invalid_call"
        );
        let tool = |name: &str| {
            catalog
                .tools
                .iter()
                .find(|t| t.name == name)
                .context("tool_not_approved")
        };
        let name = params["name"].as_str().context("invalid_tool")?;
        let args = &params["arguments"];
        tool(name)?.validate(args)?;
        let mut workspace = Workspace::new(binding, self.files.clone())?;
        let patch_digest = if let Some(patch) = prior_patch {
            tool("propose_patch")?.validate(patch)?;
            Some(workspace.propose(serde_json::from_value(patch.clone())?)?)
        } else {
            None
        };
        let mut outcome = json!({});
        let text = match name {
            "load_skill" => self
                .skills
                .get(args["name"].as_str().context("missing_skill")?)
                .context("unknown_skill")?
                .clone(),
            "read_file" => workspace
                .read(args["path"].as_str().context("invalid_path")?)?
                .to_owned(),
            "propose_patch" => {
                let reference = workspace.propose(serde_json::from_value(args.clone())?)?;
                outcome["patch"] = args.clone();
                reference
            }
            "request_test" => {
                let patch = patch_digest.context("missing_patch")?;
                let recipe = args["recipe"].as_str().context("invalid_recipe")?;
                let reference = workspace.request(recipe)?;
                outcome["testRequest"] = json!({"reference":reference,"recipe":recipe,
                    "snapshotDigest":self.digest()?,"patchDigest":patch,"status":"pending"});
                reference
            }
            _ => anyhow::bail!("unapproved_tool"),
        };
        outcome["response"] = json!({"jsonrpc":"2.0","id":id,"result":{
            "resultType":"complete","content":[{"type":"text","text":text}]}});
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests;
