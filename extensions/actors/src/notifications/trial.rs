//! Fake-clock playback against the real queue. The synthetic provider
//! receives serialized messages and never has a source credential.
use super::delivery::{Callback, Notice, Outcome};
use super::ingress::{Event, State};
use super::*;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
};

#[derive(Deserialize)]
struct Cases {
    version: String,
    route: String,
    component: String,
    paging: Vec<Case>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Case {
    id: String,
    events: Vec<(i64, String)>,
    stages_at: Vec<i64>,
    operator_at: Option<i64>,
}

fn receive(n: &Notice) -> Result<Notice> {
    let (mut a, b) = UnixStream::pair()?;
    let wire = serde_jcs::to_vec(n)?;
    ensure!(wire.len() < 2048, "oversize notice");
    a.write_all(&wire)?;
    drop(a);
    Ok(serde_json::from_reader(b.take(2048))?)
}

pub fn trial() -> Result<Value> {
    let cases: Cases =
        serde_json::from_str(include_str!("../../contract/17-oversight-cases.json"))?;
    let expected = BTreeSet::from([
        "no-answer",
        "answered-is-not-acknowledged",
        "ack-before-sms",
        "resolve-after-sms",
        "failed-first-stage",
        "unrelated-ack",
    ]);
    ensure!(
        cases.version == "v1alpha1"
            && cases.component == "transfer-oversight"
            && cases.route == "17-notification-route.yaml"
            && cases.paging.len() == 6
            && cases
                .paging
                .iter()
                .map(|c| c.id.as_str())
                .collect::<BTreeSet<_>>()
                == expected,
        "incomplete paging fixture"
    );
    let mut reports = vec![];
    for case in cases.paging {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sender.db");
        let mut sender = Sender::open(&path)?;
        let b = sender.def.by_component(&cases.component)?.clone();
        let mut ev = Event {
            kind: b.r#match.kind.clone(),
            severity: "critical".into(),
            episode: case.id.clone(),
            revision: 1,
            state: State::Open,
            binding_digest: Some(sender.def.pin(&b)?),
        };
        let receipt = sender.event(&b.publisher, &ev, 0)?;
        let reference = receipt["deliveryRef"]
            .as_str()
            .context("missing reference")?;
        let mut events = case.events.iter().peekable();
        let mut received = Vec::<(i64, Notice)>::new();
        let mut ack = None;
        for at in 0..=900 {
            while let Some((_, input)) = events.next_if(|(t, _)| *t == at) {
                match input.as_str() {
                    "restart" => {
                        drop(sender);
                        sender = Sender::open(&path)?;
                    }
                    "repeat" => ensure!(
                        receipt == sender.event(&b.publisher, &ev, at)?,
                        "deduplication failure"
                    ),
                    "source-resolved" => {
                        ev.state = State::Resolved;
                        ev.revision += 1;
                        sender.event(&b.publisher, &ev, at)?;
                    }
                    "human-ack" => {
                        sender.acknowledge(
                            &b.component,
                            ("responder-a", false),
                            reference,
                            ev.revision,
                            "reviewed",
                            at,
                        )?;
                        ack = Some(at);
                    }
                    "other-tenant-ack" | "other-publisher-ack" => {
                        let wrong = if input == "other-tenant-ack" {
                            "transfer-other"
                        } else {
                            "runner-health"
                        };
                        ensure!(
                            sender
                                .acknowledge(
                                    wrong,
                                    ("other", false),
                                    reference,
                                    ev.revision,
                                    "reviewed",
                                    at
                                )
                                .is_err(),
                            "cross-source acknowledgment"
                        );
                    }
                    "voice-answered" | "email-failed" | "slack-failed" => {
                        let (ch, _) = input.split_once('-').context("callback")?;
                        let (_, n) = received
                            .iter()
                            .find(|(_, n)| n.channel == ch)
                            .context("missing send")?;
                        let cb = Callback {
                            id: n.id.clone(),
                            provider_ref: n.provider_ref.clone(),
                            event: input.clone(),
                            outcome: if ch == "voice" {
                                Outcome::Answered
                            } else {
                                Outcome::Failed
                            },
                        };
                        sender.callback(&b.component, &cb, at)?;
                        ensure!(
                            sender.callback(&b.component, &cb, at).is_err(),
                            "callback replay"
                        );
                    }
                    _ => bail!("unknown simulation"),
                }
            }
            let due: bool = sender.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sends WHERE state='queued' AND due<=?)",
                [at],
                |r| r.get(0),
            )?;
            if due {
                while let Some(n) = sender.claim(at)? {
                    let got = receive(&n)?;
                    ensure!(got.delivery_ref == reference, "unrelated delivery");
                    sender.settle(&n, Outcome::Accepted, at)?;
                    received.push((at, got));
                }
            }
        }
        ensure!(events.next().is_none(), "out-of-range event");
        let actual = received
            .iter()
            .map(|(t, n)| (*t, n.channel.clone(), n.target.clone()))
            .collect::<Vec<_>>();
        let mut wanted = vec![];
        for (stage, at) in case
            .stages_at
            .iter()
            .enumerate()
            .map(|(i, t)| (sender.def.route.stages[i].id.as_str(), *t))
            .chain(case.operator_at.map(|t| (OPERATOR, t)))
        {
            for (ch, target) in &b.destinations[stage] {
                wanted.push((at, ch.clone(), target.clone()));
            }
        }
        ensure!(
            actual == wanted,
            "wrong stage time, duplicate, channel or recipient for {}",
            case.id
        );
        reports.push(
            json!({"case":case.id,"stagesAt":case.stages_at,"operatorAt":case.operator_at,
            "humanAckAt":ack,"received":actual.len(),"through":900}),
        );
    }
    Ok(json!({"localOnly":true,"externalSends":0,"paging":reports}))
}
