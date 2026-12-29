use super::*;
use crate::{environment::demo_binding, harness::connected::Snapshot};
use std::cell::RefCell;

struct Trial {
    plan: Value,
    calls: RefCell<Vec<Value>>,
    deny: Option<u64>,
}

impl Trial {
    fn new() -> Self {
        let mut binding = demo_binding();
        binding.expires_at = time::OffsetDateTime::now_utc().unix_timestamp() + 100;
        let snapshot:Snapshot=serde_json::from_value(json!({"files":{"src/lib.rs":"pub fn abc() {}","tests/stock.rs":"abc()"},"editable":"src/lib.rs"})).unwrap();
        let catalog = snapshot.catalog(&binding, &["read_file".into()]).unwrap();
        let plan = json!({"run":binding.run,"attempt":binding.attempt,"generation":binding.generation,
            "deadline":binding.expires_at,"harness":"rig@1","input":"Review this file.",
            "snapshotDigest":snapshot.digest().unwrap(),"catalogDigest":digest(&catalog).unwrap(),"catalog":catalog});
        Self {
            plan,
            calls: RefCell::default(),
            deny: None,
        }
    }
    async fn run(&self, change: impl FnOnce(&mut [Value])) -> Result<Vec<Value>> {
        let tool = &self.plan["catalog"]["tools"][0];
        let args = json!({"path":"src/lib.rs"});
        let model = |turn| {
            json!({"kind":"model","body":json!({"model":"code-review","turn":turn,
            "history":vec![json!({});(turn-1)*2],"prompt":{},
            "tools":[{"name":"read_file","description":"read_file","parameters":tool["inputSchema"]}]}).to_string()})
        };
        let mut frames = vec![
            json!({"kind":"ready","revision":"rig@1","sdk":"0.47.2","denied":true}),
            json!({"kind":"discovery","names":["read_file"]}),
            model(1usize),
            json!({"kind":"tool","name":"read_file","id":"call_0","args":args}),
            model(2usize),
            json!({"kind":"done","content":[{"type":"text","text":"reviewed"}]}),
        ];
        change(&mut frames);
        let input = frames.iter().map(|v| format!("{v}\n")).collect::<String>();
        let mut output = Vec::new();
        drive(
            self,
            "review-8",
            self.plan["deadline"].as_i64().unwrap(),
            "rig@1",
            input.as_bytes(),
            &mut output,
        )
        .await?;
        String::from_utf8(output)?
            .lines()
            .map(|line| Ok(api::parse_object(line.as_bytes())?["value"].clone()))
            .collect()
    }
}

impl Gateway for Trial {
    async fn wait(&self) {
        panic!("unexpected retry")
    }
    async fn submit(&self, body: &Value) -> Result<(u16, Value)> {
        let mut calls = self.calls.borrow_mut();
        let seq = calls.len() as u64;
        let request = &body["worker"];
        calls.push(request.clone());
        assert_eq!(body["attempt"], "review-8");
        if seq == 0 {
            assert_eq!(request, &json!({"kind":"ready","harness":"rig@1"}));
            return Ok((200, json!({"ready":true,"plan":self.plan})));
        }
        assert_eq!(request["sequence"], seq);
        assert_eq!(request["run"], "development");
        assert_eq!(request["generation"], 3);
        if self.deny == Some(seq) {
            return Ok((403, json!({})));
        }
        let catalog: Catalog = serde_json::from_value(self.plan["catalog"].clone())?;
        let reply = match request["kind"].as_str().unwrap() {
            "mcp" if seq == 1 => {
                assert_eq!(
                    request["request"],
                    json!({"jsonrpc":"2.0","id":seq,"method":"tools/list","params":{}})
                );
                json!({"response":catalog.discovery(seq)})
            }
            "mcp" => {
                assert_eq!(
                    request["request"],
                    json!({"jsonrpc":"2.0","id":seq,"method":"tools/call",
                    "params":{"name":"read_file","arguments":{"path":"src/lib.rs"}}})
                );
                json!({"response":{"jsonrpc":"2.0","id":seq,"result":{"resultType":"complete","content":[{"type":"text","text":"pub fn abc() {}"}]}}})
            }
            "model" => {
                let projected = Worker::project(Driver::Rig, &catalog)?;
                assert_eq!(
                    request["surface"],
                    api::parse_object(&projected.model_payload()?)?
                );
                if seq == 3 {
                    json!({"reply":{"tool":{"name":"read_file","arguments":{"path":"src/lib.rs"}}}})
                } else {
                    json!({"reply":{"output":"reviewed"}})
                }
            }
            "progress" | "result" => json!({"accepted":true}),
            _ => panic!("unexpected worker method"),
        };
        Ok((200, reply))
    }
}

#[tokio::test]
async fn native_dialogue_uses_only_captured_surface_and_exact_pending_call() -> Result<()> {
    let trial = Trial::new();
    let replies = trial.run(|_| {}).await?;
    assert_eq!(replies[0]["input"], "Review this file.");
    assert_eq!(replies[3], "pub fn abc() {}");
    let calls = trial.calls.borrow();
    assert_eq!(calls.len(), 7);
    assert_eq!(calls[2]["stage"], "started");
    assert_eq!(calls[6]["output"], "reviewed");
    assert!(!json!(*calls).to_string().contains("pub fn abc"));
    Ok(())
}

#[tokio::test]
async fn sdk_or_plan_drift_never_authorizes_an_extra_call() {
    for (frame, key, value, accepted) in [
        (0, "denied", json!(false), 0),
        (1, "names", json!(["read_file", "shell"]), 2),
        (2, "body", json!("{}"), 3),
        (3, "args", json!({"path":"tests/stock.rs"}), 4),
        (5, "content", json!([{"type":"text","text":"forged"}]), 6),
    ] {
        let trial = Trial::new();
        assert!(
            trial
                .run(|frames| frames[frame][key] = value)
                .await
                .is_err()
        );
        let calls = trial.calls.borrow();
        if accepted == 0 {
            assert!(calls.is_empty());
        } else {
            assert_eq!(calls.len(), accepted + 1);
            assert_eq!(calls[accepted]["failure"], "failed");
        }
    }
    let mut trial = Trial::new();
    trial.plan["catalog"]["revision"] = json!(20);
    assert!(trial.run(|_| {}).await.is_err());
    assert_eq!(trial.calls.borrow()[1]["failure"], "failed");
}

#[tokio::test]
async fn revocation_ends_the_channel_without_followup_or_retry() {
    for sequence in 1..=6 {
        let trial = Trial {
            deny: Some(sequence),
            ..Trial::new()
        };
        assert!(trial.run(|_| {}).await.is_err());
        assert_eq!(trial.calls.borrow().len(), sequence as usize + 1);
    }
}
