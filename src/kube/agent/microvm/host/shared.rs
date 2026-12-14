use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, ensure};

use crate::kube::microvm_shared::{HostBudget, MAX_GROUPS, Reservations};
use super::super::super::runtime::{SharedVmSpec, VmBudget};
use super::super::state::{GroupVm, SharedMember};
use super::{BootCancellation, Host, Phase, Process, image};

const MIB: u64 = 1024 * 1024;

fn group_budget(config: &SharedVmSpec) -> Result<VmBudget> {
    let budget = HostBudget::new(config.cpu_milli, config.memory_bytes);
    Ok(VmBudget {
        memory_mib: usize::try_from(budget.guest_mib())?,
        vcpus: u8::try_from(budget.cpu_milli.div_ceil(1000))?,
        host_memory_bytes: budget.memory_bytes,
        host_cpu_milli: budget.cpu_milli,
    })
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl Host {
    pub(in crate::kube::agent) fn shared_reservations(&self) -> Result<Reservations> {
        let mut groups = Reservations::new();
        for group in self.journal.groups()? {
            let budget = HostBudget { cpu_milli: group.budget.host_cpu_milli, memory_bytes: group.budget.host_memory_bytes };
            ensure!(groups.insert(group.config.class_uid, budget).is_none(), "duplicate shared microVM class reservation");
        }
        Ok(groups)
    }

    pub(super) fn check_host_budget(&self, requested: VmBudget) -> Result<()> {
        let dedicated = self.journal.list()?.into_iter().filter(|vm| vm.shared.is_none() && vm.phase != Phase::Stopped).map(|vm| vm.budget);
        let groups = self.journal.groups()?.into_iter().map(|group| group.budget);
        let (memory, cpu) = dedicated.chain(groups).fold((requested.host_memory_bytes, requested.host_cpu_milli), |(memory, cpu), budget| {
            (memory.saturating_add(budget.host_memory_bytes), cpu.saturating_add(budget.host_cpu_milli))
        });
        ensure!(memory <= self.memory_budget && cpu <= self.cpu_budget,
            "insufficient node capacity for microVM sandbox ({} MiB and {}m CPU required)",
            requested.host_memory_bytes / MIB, requested.host_cpu_milli);
        Ok(())
    }

    pub(super) async fn reserve_group(
        &self, config: &SharedVmSpec, (requested_cpu, requested_memory): (u64, u64), cancel: &BootCancellation,
    ) -> Result<SharedMember> {
        let group_id = GroupVm::identity(config);
        let mut cpu_milli = requested_cpu;
        let mut memory_bytes = requested_memory;
        let current = self.journal.list()?;
        for member in current.iter().filter(|record| record.phase != Phase::Stopped).filter_map(|record| record.shared.as_ref()) {
            if member.group == group_id {
                cpu_milli = cpu_milli.saturating_add(member.cpu_milli);
                memory_bytes = memory_bytes.saturating_add(member.memory_bytes);
            }
        }
        ensure!(cpu_milli <= config.cpu_milli && memory_bytes <= config.memory_bytes,
            "shared microVM group capacity exhausted ({} MiB and {}m requested of {} MiB and {}m)",
            memory_bytes.div_ceil(MIB), cpu_milli, config.memory_bytes / MIB, config.cpu_milli);
        let group = if let Some(group) = self.journal.group(&group_id)? {
            ensure!(group.phase == Phase::Ready && &group.config == config && group.fingerprint == self.assets.identity.fingerprint,
                "shared microVM group is recovering or awaiting a drain after guest assets changed");
            ensure!(Process::new(&group.generation)?.alive().await?, "shared microVM group is recovering from VM loss");
            group
        } else {
            ensure!(self.journal.groups()?.len() < MAX_GROUPS, "shared microVM group limit reached on this node");
            let budget = group_budget(config)?;
            self.check_host_budget(budget)?;
            let mut group = GroupVm::pending(config.clone(), image::random_hex(16), self.assets.identity.fingerprint.clone(),
                self.assets.identity.release.clone(), budget);
            self.journal.save_group(&group)?;
            let process = Process::new(&group.generation)?;
            match self.start_guest(&process, budget, &group.release, true, cancel).await {
                Ok(boot_id) => group.boot_id = Some(boot_id),
                Err(error) => {
                    // No member record exists yet. Retire only this new
                    // generation, leaving failed cleanup to the sweeper.
                    if let Err(cleanup) = self.sweep_group(group).await {
                        eprintln!("node-agent: recovering failed microVM group {group_id}: {cleanup:#}");
                    }
                    return Err(error);
                }
            }
            group.phase = Phase::Ready;
            group.idle_since = Some(now());
            self.journal.save_group(&group)?;
            group
        };
        Ok(SharedMember { group: group.id, generation: group.generation,
            cpu_milli: requested_cpu, memory_bytes: requested_memory })
    }

    pub(super) async fn sweep_groups(&self) -> Result<()> {
        for group in self.journal.groups()? {
            // A busy export can keep one generation in Deleting. Retry that
            // journal on the next sweep without stalling other groups.
            let id = group.id.clone();
            if let Err(error) = self.sweep_group(group).await {
                eprintln!("node-agent: shared microVM group {id} cleanup: {error:#}");
            }
        }
        Ok(())
    }

    async fn sweep_group(&self, mut group: GroupVm) -> Result<()> {
        let process = Process::new(&group.generation)?;
        let mut members = self.journal.list()?.into_iter().filter(|record| record.phase != Phase::Stopped
            && record.shared.as_ref().is_some_and(|member| member.group == group.id && member.generation == group.generation)).collect::<Vec<_>>();
        if group.phase == Phase::Ready && process.populated()? {
            if !members.is_empty() {
                if group.idle_since.take().is_some() {
                    self.journal.save_group(&group)?;
                }
                return Ok(());
            }
            let idle = match group.idle_since {
                Some(idle) => idle,
                None => {
                    let idle = now();
                    group.idle_since = Some(idle);
                    self.journal.save_group(&group)?;
                    idle
                }
            };
            if now().saturating_sub(idle) < group.config.idle_seconds {
                return Ok(());
            }
        }
        group.phase = Phase::Deleting;
        self.journal.save_group(&group)?;
        process.stop().await?;
        process.remove_network().await?;
        for record in &mut members {
            self.cleanup(record).await?;
        }
        process.cleanup_run()?;
        self.journal.forget_group(&group.id)?;
        Ok(())
    }
}
