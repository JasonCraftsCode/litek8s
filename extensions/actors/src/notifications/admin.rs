use super::*;

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum Change {
    Preset {
        target: String,
    },
    Replace {
        stage: String,
        channel: String,
        target: String,
    },
    Disable {
        disabled: bool,
    },
    Mute {
        until: i64,
    },
    Exclude {
        target: String,
        excluded: bool,
    },
    Quota {
        sms: i64,
        voice: i64,
        total: i64,
    },
    OfferWarning {
        enabled: bool,
    },
    Rollback {
        revision: i64,
    },
}

fn propose(db: &Connection, def: &Definition, c: &str, change: &Change, at: i64) -> Result<Active> {
    let mut active = Active::load(db, c, None)?;
    let b = &mut active.binding;
    match change {
        Change::Preset { target } => {
            let channel = def.contact(c, target)?;
            b.destinations.insert(
                "initial".into(),
                BTreeMap::from([(channel.to_string(), target.clone())]),
            );
        }
        Change::Replace {
            stage,
            channel,
            target,
        } => {
            let d = b.destinations.get_mut(stage).context("no stage")?;
            *d.get_mut(channel).context("unoffered channel")? = target.clone();
        }
        Change::Disable { disabled } => active.disabled = *disabled,
        Change::Mute { until } => {
            ensure!(
                *until == 0 || (at < *until && *until <= at + 86400),
                "mute requires expiry"
            );
            active.muted_until = *until;
        }
        Change::Exclude { target, excluded } => {
            def.contact(c, target)?;
            if *excluded {
                active.excluded.insert(target.clone());
            } else {
                active.excluded.remove(target);
            }
        }
        Change::Quota { sms, voice, total } => {
            ensure!(
                [sms, voice, total]
                    .into_iter()
                    .all(|n| (0..=100_000).contains(n)),
                "unbounded quota"
            );
            active.sms_limit = *sms;
            active.voice_limit = *voice;
            active.total_limit = *total;
        }
        Change::OfferWarning { enabled } => active.warning = *enabled,
        Change::Rollback { revision } => {
            ensure!(*revision < b.revision, "invalid rollback");
            let old = Active::load(db, c, Some(*revision))?;
            // A rollback cannot restore a revoked contact, raise a spending
            // limit or re-enable a disabled source.
            b.destinations = old.binding.destinations;
        }
    }
    def.validate(b)?;
    b.revision += 1;
    Ok(active)
}

pub(super) fn masked(c: &str, target: &str) -> Result<String> {
    Ok(format!("contact-{}", &digest(&(c, target))?[..12]))
}

pub(super) fn outline(active: &Active, def: &Definition) -> Result<Value> {
    let b = &active.binding;
    let mut stages = vec![];
    for (stage, at) in def.route.steps() {
        let mut contacts = vec![];
        for (channel, target) in &b.destinations[stage] {
            contacts.push(
                json!({"channel":channel,"masked":masked(&b.component,target)?,
                "eligible":!active.excluded.contains(target)}),
            );
        }
        stages.push(json!({"stage":stage,"afterSeconds":at,"contacts":contacts}));
    }
    Ok(
        json!({"component":b.component,"publisher":b.publisher,"scope":b.scope,"match":b.r#match,
        "warningOffered":active.warning,"route":b.route_ref,"routeRevision":def.route.revision,
        "bindingRevision":b.revision,"stages":stages,"disabled":active.disabled,"mutedUntil":active.muted_until,
        "dailyUnits":{"sms":active.sms_limit,"voice":active.voice_limit,"total":active.total_limit},
        "localOnly":true,"missing":["realEmail","realSlack","paidSms","paidVoice","externalDelivery"]}),
    )
}

impl Sender {
    pub(super) fn preview(&self, c: &str, change: &Change, at: i64) -> Result<Value> {
        let next = propose(&self.db, &self.def, c, change, at)?;
        Ok(
            json!({"active":outline(&Active::load(&self.db,c,None)?,&self.def)?,
            "proposed":outline(&next,&self.def)?,"review":digest(&(&self.def.route,&next))?}),
        )
    }

    pub(super) fn apply(
        &mut self,
        c: &str,
        who: &str,
        change: &Change,
        review: &str,
        reason: &str,
        at: i64,
    ) -> Result<Value> {
        ensure!(
            valid_id(who) && valid_id(reason),
            "actor and reason required"
        );
        self.write(at, |db, def| {
            let active = propose(db, def, c, change, at)?;
            ensure!(
                digest(&(&def.route, &active))? == review,
                "stale or missing review"
            );
            active.save(db)?;
            let snapshot = outline(&active, def)?;
            record(
                db,
                &active.binding,
                at,
                "changed",
                json!({"by":who,"reason":reason,"review":review,
                "action":serde_json::to_value(change)?["action"],"configuration":snapshot}),
            )?;
            Ok(snapshot)
        })
    }
}
