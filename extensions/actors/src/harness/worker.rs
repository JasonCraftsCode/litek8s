//! The credential-free end of a worker adapter. These are the extension's
//! wire aliases and configuration contracts for scripted workers. They do
//! not imply that a native SDK honors its settings on an unqualified image.
use super::*;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Driver {
    Goose,
    GooseManaged,
    Rig,
    Pi,
}

impl Driver {
    pub fn resolve(revision: &str) -> Result<Self> {
        match revision {
            "goose-managed@1" => Ok(Self::GooseManaged),
            "goose@1" => Ok(Self::Goose),
            "rig@1" => Ok(Self::Rig),
            "pi@1" => Ok(Self::Pi),
            _ => anyhow::bail!("unsupported_adapter"),
        }
    }
    pub fn inventory(self) -> &'static str {
        match self {
            Self::GooseManaged => "goose@1.64.0/oi-kit-agent@0.1.0-alpha.17",
            Self::Goose => "goose@1.64.0",
            Self::Rig => "rig-agent@0.47.2",
            Self::Pi => "pi@1.12.0",
        }
    }
    pub(crate) fn alias(self, tool: &Tool) -> String {
        match self {
            Self::Goose => format!("{}__{}", tool.server, tool.name),
            Self::Rig | Self::GooseManaged => tool.name.clone(),
            Self::Pi => format!("{}_{}", tool.server, tool.name),
        }
    }
}

/// Capture the complete tool surface, including any provider-hosted tools.
/// An unknown tool shape or field cannot be dropped during translation.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    model: String,
    tools: Vec<Function>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Function {
    name: String,
    parameters: Value,
}

pub struct Worker {
    driver: Driver,
    pin: Catalog,
    aliases: BTreeMap<String, Tool>,
}

impl Worker {
    pub fn project(driver: Driver, pin: &Catalog) -> Result<Self> {
        let mut aliases = BTreeMap::new();
        for tool in &pin.tools {
            ensure!(
                tool.server == SERVER && tool.audience == AUDIENCE && tool.protocol == PROTOCOL,
                "unapproved_server"
            );
            ensure!(
                aliases.insert(driver.alias(tool), tool.clone()).is_none(),
                "tool_collision"
            );
        }
        Ok(Self {
            driver,
            pin: pin.clone(),
            aliases,
        })
    }

    /// Empty allowlists are unsafe in some clients. Omit the server entirely.
    pub fn configuration(&self) -> Value {
        let mut settings = json!({
            "driver":self.driver,"upstream":self.driver.inventory(),"attempt":self.pin.attempt,
            "generation":self.pin.generation,"revision":self.pin.revision,"expiresAt":self.pin.expires_at,
            "model":self.pin.model,"localTools":[],"projectDiscovery":false,"childAgents":false,
        });
        settings["mode"] = match self.driver {
            Driver::Goose => {
                json!({"entry":"run","automaticSessionNaming":false,"extensions":false,"skills":false})
            }
            Driver::GooseManaged => {
                json!({"entry":"oi-kit-agent","extensions":false,"skills":"coordinator"})
            }
            Driver::Rig => json!({"entry":"rig-agent","historyLimit":32,"interactive":false}),
            Driver::Pi => {
                json!({"entry":"sdk","session":"memory","builtins":[],"resourceLoader":"explicit"})
            }
        };
        if !self.aliases.is_empty() {
            settings["mcp"] = json!({(SERVER):self.aliases.keys().collect::<Vec<_>>()});
        }
        settings
    }

    pub fn model_payload(&self) -> Result<Vec<u8>> {
        let tools = self
            .pin
            .tools
            .iter()
            .map(|t| Function {
                name: self.driver.alias(t),
                parameters: t.input_schema.clone(),
            })
            .collect();
        Ok(serde_jcs::to_vec(&Payload {
            model: self.pin.model.clone(),
            tools,
        })?)
    }

    /// Called on captured outbound bytes, independent of any worker report.
    pub fn inspect(&self, bytes: &[u8]) -> Result<Catalog> {
        ensure!(bytes.len() <= 65536, "oversize_payload");
        let request: Payload = serde_json::from_slice(bytes)?;
        // The scripted channel requires JCS at the boundary. In particular,
        // a repeated property in a nested schema cannot survive normalization.
        ensure!(serde_jcs::to_vec(&request)? == bytes, "ambiguous_payload");
        ensure!(
            request.model == self.pin.model && request.tools.len() == self.aliases.len(),
            "model_surface_changed"
        );
        let mut seen = BTreeSet::new();
        for function in request.tools {
            let tool = self
                .aliases
                .get(&function.name)
                .context("unknown_model_tool")?;
            ensure!(
                seen.insert(function.name) && function.parameters == tool.input_schema,
                "model_schema_changed"
            );
        }
        Ok(self.pin.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_aliases_are_closed_and_empty_catalog_omits_server() -> Result<()> {
        let mut catalog = Catalog::new(
            &crate::environment::demo_binding(),
            19,
            "code-review",
            &BTreeMap::new(),
        )?;
        for driver in [Driver::Goose, Driver::Rig, Driver::Pi] {
            let worker = Worker::project(driver, &catalog)?;
            assert!(worker.configuration().get("mcp").is_none());
            assert_eq!(worker.inspect(&worker.model_payload()?)?, catalog);
            assert!(
                worker
                    .inspect(br#"{"model":"code-review","tools":[],"web_search":true}"#)
                    .is_err()
            );
        }
        catalog.tools.push(Tool::bounded(
            "read_file",
            &Bounds {
                paths: Some(vec!["src/lib.rs".into()]),
                recipes: None,
            },
        )?);
        let goose = Worker::project(Driver::Goose, &catalog)?;
        let rig = Worker::project(Driver::Rig, &catalog)?;
        assert!(rig.inspect(&goose.model_payload()?).is_err());
        let mut actual: Value = serde_json::from_slice(&goose.model_payload()?)?;
        actual["tools"][0]["parameters"]["properties"]["path"]["enum"] = json!([".env"]);
        assert!(goose.inspect(&serde_json::to_vec(&actual)?).is_err());
        catalog.tools.push(catalog.tools[0].clone());
        assert!(Worker::project(Driver::Pi, &catalog).is_err());
        Ok(())
    }
}
