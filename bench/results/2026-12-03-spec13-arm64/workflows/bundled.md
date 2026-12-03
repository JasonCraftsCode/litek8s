# Spec 12 bundled workflow coverage

**92/100 (92%)** · gate passed

| Workflow | Earned | Required | Result |
| --- | ---: | --- | --- |
| Deploy, scale, and roll back with kubectl | 14/14 | yes | pass |
| Service routing and DNS | 15/15 | yes | pass |
| Local PVC persistence | 16/16 | yes | pass |
| Helm install, upgrade, rollback, and uninstall | 14/14 | no | pass |
| Pod and namespace network isolation | 8/8 | no | pass |
| Jobs and CronJobs | 8/8 | no | pass |
| CPU autoscaling | 0/5 | no | `workflow_hpa_cpu` (fail) |
| Memory autoscaling | 0/3 | no | `workflow_hpa_memory` (fail) |
| Place a workload across nodes | 5/5 | no | pass |
| Enforce topology spread | 4/4 | no | pass |
| Enforce Pod affinity and anti-affinity | 3/3 | no | pass |
| Recover a service after Pod failure | 5/5 | no | pass |
