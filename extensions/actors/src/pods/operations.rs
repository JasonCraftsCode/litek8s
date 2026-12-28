use super::*;

/// Only a single approved annotation may be changed. No arbitrary object,
/// ownerReference, subresource, controller or release can pass this boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edit {
    PatchNote(String),
    UpdateNote(String),
    Delete,
}
impl Edit {
    fn verb(&self) -> Verb {
        match self {
            Self::PatchNote(_) => Verb::Patch,
            Self::UpdateNote(_) => Verb::Update,
            Self::Delete => Verb::Delete,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Read(Verb),
    Change(Edit),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct View {
    pub name: String,
    pub uid: String,
    pub phase: String,
    pub version: String,
}
impl View {
    fn from(pod: &Pod, obs: &Observation) -> Result<Self> {
        Ok(View {
            name: pod.name.clone(),
            uid: pod.uid.clone(),
            phase: obs.pod["status"]["phase"]
                .as_str()
                .unwrap_or("Unknown")
                .to_owned(),
            version: obs.pod["metadata"]["resourceVersion"]
                .as_str()
                .context("missing version")?
                .into(),
        })
    }
}
pub struct Stream {
    pod: Pod,
    revision: u64,
    closed: watch::Receiver<bool>,
}
impl Stream {
    pub fn is_closed(&self) -> bool {
        *self.closed.borrow() || self.closed.has_changed().is_err()
    }
    pub async fn closed(&mut self) {
        if !self.is_closed() {
            let _ = self.closed.changed().await;
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Queued {
    principal: String,
    grant: Grant,
    version: String,
    edit: Edit,
}

impl<C: Cluster> Registry<C> {
    fn check(
        &self,
        peer: &C::Peer,
        pod: &Pod,
        revision: u64,
        action: &Action,
    ) -> Result<(Grant, View, String)> {
        let (grant, obs) = self.live(pod, revision)?;
        let verb = match action {
            Action::Read(v @ (Verb::Get | Verb::List | Verb::Watch)) => *v,
            Action::Read(_) => anyhow::bail!("invalid read"),
            Action::Change(e) => e.verb(),
        };
        ensure!(grant.access.verbs().contains(&verb), "Pod unavailable");
        let caller = self.cluster.authorize(peer, &grant, action)?;
        ensure!(
            caller.service_account == RUNNER,
            "unauthorized service account"
        );
        let principal = caller.actor;
        ensure!(!principal.is_empty(), "missing actor identity");
        Ok((grant, View::from(pod, &obs)?, principal))
    }
    fn read(&mut self, peer: &C::Peer, pod: &Pod, revision: u64, verb: Verb) -> Result<View> {
        let key = pod.key()?;
        let (_, view, _) = self
            .check(peer, pod, revision, &Action::Read(verb))
            .inspect_err(|_| self.invalidate(&key))?;
        self.cache.insert(key, view.clone());
        Ok(view)
    }
    pub fn get(&mut self, peer: &C::Peer, pod: &Pod, revision: u64) -> Result<View> {
        self.read(peer, pod, revision, Verb::Get)
    }
    pub fn list_named(
        &mut self,
        peer: &C::Peer,
        pod: &Pod,
        revision: u64,
        selector: &str,
    ) -> Result<View> {
        ensure!(selector == pod.selector()?, "exact selector required");
        self.read(peer, pod, revision, Verb::List)
    }
    pub fn watch_named(
        &mut self,
        peer: &C::Peer,
        pod: &Pod,
        revision: u64,
        selector: &str,
    ) -> Result<(Stream, View)> {
        ensure!(selector == pod.selector()?, "exact selector required");
        let view = self.read(peer, pod, revision, Verb::Watch)?;
        let closed = self
            .streams
            .entry(pod.key()?)
            .or_insert_with(|| watch::channel(false).0)
            .subscribe();
        Ok((
            Stream {
                pod: pod.clone(),
                revision,
                closed,
            },
            view,
        ))
    }
    /// Treat each Kubernetes event as a hint. Reobserve the exact identity;
    /// never forward unfiltered event payloads, including the initial snapshot.
    pub fn event(&mut self, peer: &C::Peer, stream: &Stream) -> Result<View> {
        ensure!(!stream.is_closed(), "watch closed");
        self.read(peer, &stream.pod, stream.revision, Verb::Watch)
    }
    pub fn queue(&mut self, peer: &C::Peer, pod: &Pod, revision: u64, edit: Edit) -> Result<i64> {
        let (grant, view, principal) =
            self.check(peer, pod, revision, &Action::Change(edit.clone()))?;
        let queued = Queued {
            principal,
            grant,
            version: view.version,
            edit,
        };
        self.db.execute(
            "INSERT INTO edits(pod,state,body) VALUES(?1,'queued',?2)",
            params![pod.key()?, serde_json::to_string(&queued)?],
        )?;
        Ok(self.db.last_insert_rowid())
    }
    /// Serialize actual dispatch with handoff. Persist the ambiguous state
    /// before calling the adapter. A lost reply must never trigger a resend.
    pub fn dispatch(&mut self, peer: &C::Peer, id: i64) -> Result<()> {
        let body: String = self.db.query_row(
            "SELECT body FROM edits WHERE id=?1 AND state='queued'",
            [id],
            |r| r.get(0),
        )?;
        let q: Queued = serde_json::from_str(&body)?;
        let (grant, view, principal) = self.check(
            peer,
            &q.grant.pod,
            q.grant.revision,
            &Action::Change(q.edit.clone()),
        )?;
        ensure!(
            principal == q.principal && grant == q.grant && view.version == q.version,
            "stale mutation"
        );
        ensure!(
            self.db.execute(
                "UPDATE edits SET state='sent' WHERE id=?1 AND state='queued'",
                [id]
            )? == 1,
            "already dispatched"
        );
        self.cache.remove(&grant.pod.key()?);
        self.cluster.send(id, &grant, &view.version, &q.edit)?;
        if self.cluster.acknowledged(&q.edit) {
            self.db.execute(
                "UPDATE edits SET state='settled' WHERE id=?1 AND state='sent'",
                [id],
            )?;
        }
        Ok(())
    }
}
