//! The coordinator owns the transcript. Only the exact next native call
//! can consume a model reply. The Pod never supplies history or usage.
use super::*;
use crate::runner::Assignment;

impl Coordinator {
    // Only the private model transport calls this method. A revoked worker
    // must not receive an answer, but revocation cannot erase actual usage.
    // Cancel the channel as well when an otherwise-live lease went stale.
    pub(in crate::coordinator) fn late_model_usage(
        &self,
        run: &str,
        operation: &str,
        usage: &Value,
    ) -> Result<()> {
        let mut db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("journal unavailable"))?;
        db.write(&self.cfg.tenant, i64::try_from(identity::now()?)?, |s| {
            ensure!(!s.locked, "journal fenced");
            let Some(mut r) = load(s, run)? else {
                return Ok(());
            };
            if r.session.pending.as_deref() != Some(operation)
                || r.session
                    .usage
                    .iter()
                    .any(|u| u["providerRequest"] == usage["providerRequest"])
            {
                return Ok(());
            }
            if r.status == "approved" {
                Queue::cancel(s.db, &s.a.tenant, run)?;
                r.status = "cancelled".into();
            }
            r.session.pending = None;
            r.session.usage.push(usage.clone());
            r.save(s, "reviewLateUsage", "service/gateway")
        })
    }

    pub(in crate::coordinator) fn review_worker(
        &self,
        s: &Site<'_>,
        a: &Assignment,
        request: &Value,
        completion: Option<&Value>,
    ) -> Result<Reply> {
        let Some(cfg) = self.review_config() else {
            return Ok(denied());
        };
        let Some(mut r) = load(s, &a.run)? else {
            return Ok(denied());
        };
        let Ok((binding, catalog)) = cfg.approved(s, &a.placement, &r) else {
            return Ok(denied());
        };
        if binding.run != a.run
            || binding.attempt != a.attempt
            || binding.expires_at != a.deadline
            || i64::try_from(binding.generation)? != a.generation
        {
            return Ok(denied());
        }
        let session = &mut r.session;
        if request["kind"] == "ready" {
            if *request != json!({"kind":"ready","harness":cfg.harness})
                || completion.is_some()
                || session.terminal.is_some()
                || session.pending.is_some()
            {
                return Ok(denied());
            }
            if !session.started {
                session.started = true;
                r.save(s, "reviewReady", &a.attempt)?;
            }
            return Ok((
                200,
                json!({"ready":true,"plan":{"run":a.run,"attempt":a.attempt,
                "generation":a.generation,"deadline":a.deadline,"harness":cfg.harness,"input":r.draft.input,
                "snapshotDigest":r.intent["snapshotDigest"],"catalog":catalog,"catalogDigest":r.intent["catalogDigest"]}}),
            ));
        }
        if !session.started || request["run"] != a.run || request["generation"] != a.generation {
            return Ok(denied());
        }
        let Some(seq) = request["sequence"]
            .as_u64()
            .filter(|n| (1..=32).contains(n))
        else {
            return Ok(denied());
        };
        let pin = digest(&(a.attempt.as_str(), request))?;
        let index = usize::try_from(seq - 1)?;
        if let Some((key, value)) = session.events.get(index) {
            if key == &pin {
                return Ok((200, value.clone()));
            }
            return quarantine(s, a, &mut r);
        }
        if index != session.events.len() {
            return Ok(conflict());
        }
        if session.terminal.is_some() {
            return quarantine(s, a, &mut r);
        }
        if let Some(id) = &session.pending {
            if *id != pin {
                return quarantine(s, a, &mut r);
            }
            if completion.is_none() {
                return Ok(conflict());
            }
        } else if completion.is_some() {
            return Ok(denied());
        }
        let mut event = request.clone();
        let Some(fields) = event.as_object_mut() else {
            return Ok(denied());
        };
        for name in ["run", "generation", "sequence"] {
            fields.remove(name);
        }
        let accepted = json!({"accepted":true});
        let driver = Driver::resolve(&cfg.harness)?;
        let reply = match event["kind"].as_str() {
            Some("progress")
                if matches!(event["stage"].as_str(), Some("started" | "working"))
                    && event == json!({"kind":"progress","stage":event["stage"]}) =>
            {
                accepted
            }
            Some("mcp") => {
                let rpc = &event["request"];
                if event != json!({"kind":"mcp","request":rpc}) || rpc["id"] != seq {
                    return Ok(denied());
                }
                let discovery = rpc["method"] == "tools/list";
                if !discovery {
                    let Some(last) = session.reply.as_ref() else {
                        return Ok(denied());
                    };
                    let Some(tool) = catalog
                        .tools
                        .iter()
                        .find(|t| driver.alias(t) == last["tool"]["name"])
                    else {
                        return Ok(denied());
                    };
                    if rpc["params"]
                        != json!({"name":tool.name,"arguments":last["tool"]["arguments"]})
                    {
                        return Ok(denied());
                    }
                }
                let Ok(out) = cfg.snapshot.select(&r.draft.skills)?.mcp(
                    &binding,
                    &catalog,
                    session.patch.as_ref(),
                    rpc,
                ) else {
                    return Ok(denied());
                };
                if discovery {
                    session.discovered = true;
                } else {
                    if let Some(patch) = out.get("patch") {
                        session.patch = Some(patch.clone());
                    }
                    if let Some(test) = out.get("testRequest") {
                        session.test = Some(test.clone());
                    }
                    let last = session.reply.take().context("model request required")?;
                    session
                        .history
                        .push(json!({"tool":last["tool"],"result":out["response"]["result"]}));
                }
                json!({"response":out["response"]})
            }
            Some("model") if session.discovered && session.reply.is_none() => {
                let surface = &event["surface"];
                if event != json!({"kind":"model","surface":surface})
                    || Worker::project(driver, &catalog)?
                        .inspect(&serde_jcs::to_vec(surface)?)
                        .is_err()
                {
                    return Ok(denied());
                }
                if session.usage.len() >= MAX_TURNS {
                    return Ok(refuse(429, "turn_limit"));
                }
                let Some(answer) = completion else {
                    // Commit before network I/O. An uncertain outcome consumes
                    // the send right permanently, including after a restart.
                    session.pending = Some(pin.clone());
                    let private = json!({"id":pin,"input":r.draft.input,"surface":surface,"history":session.history});
                    r.save(s, "reviewModelReserved", &a.attempt)?;
                    return Ok((201, private));
                };
                if session
                    .usage
                    .iter()
                    .any(|u| u["providerRequest"] == answer["usage"]["providerRequest"])
                {
                    return quarantine(s, a, &mut r);
                }
                session.usage.push(answer["usage"].clone());
                session.pending = None;
                session.reply = Some(answer["reply"].clone());
                json!({"reply":answer["reply"]})
            }
            Some("result") => {
                if event == json!({"kind":"result","failure":"failed"}) {
                    session.terminal = Some(json!({"failure":"failed"}));
                } else if event["output"].is_string()
                    && event == json!({"kind":"result","output":event["output"]})
                    && session
                        .reply
                        .as_ref()
                        .is_some_and(|v| v["output"] == event["output"])
                {
                    session.terminal = Some(json!({"output":event["output"]}));
                } else {
                    return Ok(denied());
                }
                accepted
            }
            _ => return Ok(denied()),
        };
        session.events.push((pin, reply.clone()));
        r.save(s, "reviewEvent", &a.attempt)?;
        Ok((200, reply))
    }
}

fn quarantine(s: &Site<'_>, a: &Assignment, r: &mut Review) -> Result<Reply> {
    r.status = "quarantined".into();
    Queue::cancel(s.db, &a.tenant, &a.run)?;
    r.save(s, "reviewQuarantined", &a.attempt)?;
    Ok(conflict())
}
