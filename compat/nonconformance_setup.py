"""Deployment requirements for the digest-checked v1.37.3 catalog.

Keep the original run, the setup for a meaningful check and the evidence
for a bundled pass separate. A tested combination is not a minimum dependency.
"""

import re

import nonconformance as nc

SETUPS = ("bundled", "extension", "fixture", "feature", "provider",
          "windows", "excluded")
# ID ranges below are only valid for this exact sorted upstream inventory.
INVENTORY = "239fa63b35ff8f5c64475ec04cebabc025f5e050c7de5df331d7e3acba1bb258"
# These driver/pattern pairs are excluded by the pinned hostpath suite.
HOSTPATH_EXCLUSIONS = {
    1247, 1256, 1258, 1261, 1265, 1266, 1267, 1268, 1270, 1272, 1291, 1293,
    1295, 1297, 1336, 1337, 1338, 1341, 1344, 1351, 1354, 1356, 1358, 1360,
    1368, 1376, 1378,
}


def platform(i, spec):
    clauses = [set(names.split(",")) for names in re.findall(r"\[Provider:([^\]]+)\]", spec)]
    if clauses:
        allowed = set.intersection(*clauses)
        if not allowed:
            return "excluded", "", "Driver and disruption suite provider lists have no common provider."
        if "local" not in allowed:
            providers = " or ".join(sorted(allowed))
            driver = re.search(r"\[Driver: ([^\]]+)\]", spec)
            extra = driver[1] if driver else {
                37: "Standalone etcd", 38: "Standalone etcd", 104: "Cloud LoadBalancer controller",
                140: "GCE private registry", 142: "GCE private registry", 568: "Node Problem Detector",
                1071: "crictl", 1530: "Default dynamic provisioner", 1531: "Default dynamic provisioner",
                1532: "Default dynamic provisioner", 1535: "AWS EBS and KMS", 2703: "GCE PD",
            }.get(i, "")
            if i in (1065, 1066, 1067):
                extra = "NVIDIA device plugin and CUDA"
            return "provider", extra, f"Requires {providers}. Check the provider-specific prerequisite."
    if i == 1534:
        # volume_provisioning.go filters subcases inside the test, after selection.
        return ("provider", "Cloud storage provisioner",
                "On local or skeleton all subcases are bypassed. Require real provisioning on a listed provider.")
    if i in (1075, 1076, 1082) or spec.startswith("[sig-windows]"):
        extra = ""
        if i == 2709:
            extra = "Windows device plugin"
        elif 2723 <= i <= 2725:
            extra = "gMSA admission and domain integration"
        return "windows", extra, "Use compatible Windows workers and images."
    if "gce-localssd-scsi-fs" in spec:
        return "fixture", "", "Requires the GCE local SSD layout. Local emulation cannot qualify GCE."


def storage(i, row):
    spec = row["spec"]
    mock = row["profile"] == "csi-mock"
    if 1120 <= i <= 1122:
        return "bundled", "", "Use default CSI support. Keep the requested driver absent for the scheduling checks."
    if 2681 <= i <= 2699:
        return ("fixture", "CSI hostpath in the recorded fixture",
                "Requires volume metrics from the specified component. A storage driver alone is insufficient.")
    if not mock and i in HOSTPATH_EXCLUSIONS:
        return "excluded", "", "Upstream excludes this exact hostpath pattern. Use a supported variant separately."
    if i in (1253, 1254, 1255, 1317, 1318) or 1331 <= i <= 1335:
        # The disruptive and subPath suites use storage/utils/pod.go KubeletCommand.
        restart = ("Use isolated SSH workers with kubelet.service controlling the real agent. "
                   "Require a new PID, heartbeat and Ready after restart. ")
        if i in (1253, 1254):
            check = ("Verify per-Pod volumeDevices links and plugin paths named for the Pod UID before "
                     "shutdown and their removal after recovery. The integrated agent lacks the Pod links.")
        elif i in (1255, 1335):
            check = "Keep the same Pod and container and read back the original bytes after restart."
        elif i in (1317, 1318):
            check = "Verify both the volume and subPath mounts by Pod UID before shutdown and removal after restart."
        else:
            check = ("Use enforcing SELinux. Verify the replacement Pod's requested label and access "
                     "to the same ReadWriteOncePod claim after recovery.")
        return "fixture", "CSI hostpath, external provisioner, worker restart", restart + check
    parts = ["Upstream CSI mock" if mock else "CSI hostpath"]
    details = ["Verify CSI support on the server and nodes."]
    if mock:
        details.append("Use the upstream mock fixture for its RPC checks.")
        if row["x86_64"] == "blocked":
            details.append("Verify node-visible publication before retrying.")
    elif "CSI Ephemeral-volume" not in spec:
        parts.append("external provisioner")
        details.append("Use the hostpath StorageClass as default.")
    if mock and ("Dynamic provisioning" in spec or 1182 <= i <= 1196):
        parts.append("external provisioner")
    if "snapshot" in spec.lower() or 1221 <= i <= 1224:
        parts.append("snapshot CRDs, controller and CSI snapshotter")
    if i == 1185:
        # csimock/base.go disables the resizer manifest for this negative control.
        details.append("Keep allowVolumeExpansion enabled and omit the external resizer. "
                       "Verify the 6Gi request, unchanged PV and PVC capacity and no Resizing condition for two minutes.")
    elif "volume-expand" in spec or "volume-modify" in spec or 1182 <= i <= 1196 or i in (1362, 1367, 1372):
        parts.append("external resizer")
    if i in (1275, 1320):
        details.append("Verify allowVolumeExpansion=false and a running consumer. "
                       "Require Forbidden from StorageClass policy. A volume-mode rejection alone is insufficient.")
    if i == 1306:
        details.append("Needs crictl and a CRI runtime for the upstream disruption helper.")
    if "volume-modify" in spec:
        details.append("Enable VolumeAttributesClass support in both sidecars.")
    if "any volume data source" in spec:
        parts.append("volume populator CRD and controller")
    if "Generic Ephemeral-volume" in spec or "Ephemeral Snapshot" in spec:
        details.append("Verify a Pod-owned PVC and its backing volume.")
    if i in (1250, 1251, 1252, 1362):
        details.append("Requires raw block expansion support, including the device path for NodeExpandVolume. "
                       "Verify device size and preserved data independently of PVC status.")
        return "feature", ", ".join(parts), " ".join(details)
    if i == 1137:
        details.append("Use the actual supported --node-os-distro and a mount-capable hook driver with "
                       "seLinuxMount enabled. Verify an unlabeled Running Pod using ReadWriteOncePod and "
                       "empty stage and publish mount flags. This control cannot demonstrate SELinux enforcement.")
    elif "SELinux" in spec or 1135 <= i <= 1175:
        details.append("Requires SELinux-enabled nodes.")
    return "extension", ", ".join(parts), " ".join(details)


def devices(i):
    if i in (59, 934, 935) or 955 <= i <= 988 or 999 <= i <= 1001:
        return ("bundled", "", "Use default DRA support without a registered node driver. "
                "API and synthetic control-plane checks do not prove device preparation.")
    driver = "Upstream DRA test driver"
    note = "Verify DRA support, plugin registration and CDI paths."
    if i in (941, 953, 954, 1028):
        driver += ", sample device plugin"
        note += " Verify the device plugin listener and provide the device paths."
    if i == 950:
        note += " Zero-request control, no allocation expected."
    if 1047 <= i <= 1049:
        note += " Match the driver RPC versions in the test name."
    return "extension", driver, note


def iscsi_fixture(i):
    # Keep pre-attached SELinux controls and unsupported patterns separate.
    if i in (1958, 1959, 1960):
        return "native-iscsi-block-restart"
    if i in (1965, 1967, 1970, 1971, 1972):
        return "native-iscsi-block"
    if i in (1939, 1978):
        return "native-iscsi-disruption"
    if i in (1950, 1951, 1989, 1990, 2001):
        return "native-iscsi-restart"
    if 1934 <= i <= 1957 or 1973 <= i <= 1996 or i in (2006, 2008, 2011, 2012):
        return "native-iscsi-filesystem"


def local_media_fixture(i):
    # The upstream driver creates a fresh loop for each PV. Directory,
    # preformatted, SELinux and expansion controls use different backing.
    if i in (2013, 2014, 2015):
        return "local-raw-restart"
    if i in (2020, 2022, 2025, 2026, 2027, 2595, 2596, 2600, 2601):
        return "local-raw"
    if i in (2044, 2045, 2054):
        return "local-blank-restart"
    if i == 2033:
        return "local-blank-disruption"
    if 2028 <= i <= 2049 or i in (2059, 2061) or 2609 <= i <= 2615:
        return "local-blank"


def nfs_fixture(i):
    # Historical profiles stay immutable. Only the reviewed native cases
    # can use a registered export. Keep protocols and disruptions separate.
    if i == 1533:
        return "external-provisioner-rbac"
    if i in (1073, 1074):
        return "nfs-outage"
    if i in (2564, 2565, 2566):
        return "nfs-static-restart"
    if 2574 <= i <= 2584 and i != 2577:
        return "nfs-static"
    if 2329 <= i <= 2453:
        offset = 63 if i >= 2391 else 0
        protocol = "nfs4" if offset else "nfs3"
        case = i - offset
        if case in (2343, 2354, 2355, 2364):
            return f"{protocol}-cri-recovery" if case == 2343 else f"{protocol}-worker-restart"
        if case in (2329, 2332, *range(2338, 2360), *range(2367, 2372), 2374, 2375, 2376,
                    2379, 2380, 2381, *range(2383, 2391)):
            return f"{protocol}-native"
    return None


def nfs_requirements(i, fixture):
    if fixture == "nfs-outage":
        return ("fixture", "NFS server and node clients",
                "Use the local SSH provider and a registered inline export. The test expects client deletion "
                "to fail during the outage and the mount to persist. Record actual UID mounts and deletion "
                "timing separately. Successful early cleanup fails the stock assertion.")
    if fixture == "external-provisioner-rbac":
        return ("extension", "External NFS provisioner",
                "Use the upstream role binding. Verify Filesystem PV, claim binding and external deletion. No client I/O.")
    if fixture in ("nfs-static", "nfs-static-restart"):
        restart = (" Use local SSH and restart the worker independently of the API."
                   if fixture == "nfs-static-restart" else "")
        return ("fixture", "NFS server and node clients",
                "Use the stock server Pod. For consumers register the actual PV UID and v3 /exports endpoint. "
                "Verify the requested transition, I/O or final unmount." + restart)
    components = "External NFS provisioner, NFS server and node clients"
    if i in (2387, 2450):
        return ("fixture", components,
                "Check rejection of block mode after both objects bind. Require a FailedMount event for the "
                "raw device. SELinux rejection also leaves the Pod Pending and cannot qualify.")
    protocol = "3" if fixture.startswith("nfs3-") else "4.0"
    note = (f"Register the stock export for TCP vers={protocol}. Use enforcing workers for labeled Pods. "
            "Verify each client mount by Pod UID, the requested assertions, unmount and reclaim.")
    if fixture.endswith("-worker-restart"):
        note += " Use local SSH with a separate worker service and check PID and heartbeat."
    if fixture.endswith("-cri-recovery"):
        note += (" Use a dedicated worker with --node-dir=/var/lib/kubelet and crictl on its containerd socket. "
                 "Confirm the stock hostexec command detached the volume-subpaths bind, the NFS root survived "
                 "and the replacement container received a restored bind.")
    return "fixture", components, note


def requirements(row):
    i = int(row["id"])
    p = row["profile"]
    gate = platform(i, row["spec"])
    if gate:
        return gate
    if fixture := iscsi_fixture(i):
        if fixture.endswith("-disruption"):
            return ("fixture", "Native iSCSI with CRI recovery",
                    "Use a dedicated Linux containerd worker with crictl and --node-dir=/var/lib/kubelet. "
                    "Verify the authorized upstream LUN, detached and restored subPath, unchanged root mount, "
                    "container restart and final logout.")
        note = ("Use a dedicated Linux crun guest, the privileged upstream target and open-iscsi. "
                "Check authorization, target, session, LUN, actual publication and final logout. ")
        if fixture.endswith("-restart"):
            note += "Verify SSH, independent worker restart, PID change and recovery. "
        return "fixture", "Native iSCSI", note + ("Never format Block." if "-block" in fixture else
                                                "Require the original filesystem and UUID.")
    if fixture := local_media_fixture(i):
        note = ("Use an isolated Linux crun worker and a disposable loop device on dedicated scratch. "
                "Verify the backing file, boot ID, disk sequence, PV UID and exclusive assignment. ")
        if fixture.endswith("-restart"):
            note += "Require SSH to a restartable kubelet.service, PID change, heartbeat and Pod UID checks. "
        if fixture.endswith("-disruption"):
            note += "Verify the requested disruption and recovery actually occurred. "
        if fixture.startswith("local-raw"):
            return ("fixture", "Registered local Block device", note +
                    "Check volumeDevices, mismatch or unused behavior, no filesystem and final detach.")
        return ("feature", "Local PV filesystem preparation", note +
                "Require blank media and explicit first-format authorization. Verify ext4, data and teardown. "
                "Never preformat or substitute an existing directory.")
    if fixture := nfs_fixture(i):
        return nfs_requirements(i, fixture)
    if p == "upstream" or i in (9, 10):
        return "excluded", "", "Upstream or driver excludes this combination. See requirement and note."
    if "[FeatureGate:AtomicWriteVolumeUserFields]" in row["spec"]:
        return ("feature", "AtomicWriteVolumeUserFields",
                "Requires the v1.37 alpha gate on the API server and Linux worker. "
                "Verify defaultUser and per-item user ownership. Pod runAsUser alone cannot apply these overrides.")
    if i == 831:
        return ("bundled", "",
                "Use a fresh isolated cluster with --terminated-pod-gc-threshold=100 on the API server "
                "and no other terminated Pods. Verify 100 of 1000 Failed Pods remain before cleanup.")
    if p in ("csi", "csi-mock"):
        return storage(i, row)
    if p == "dra":
        return devices(i)
    if p == "dual-stack":
        return ("extension", "Dual-stack CNI, kube-router, kube-proxy",
                "Recorded external network stack. Verify IPv4 and IPv6 routing, including egress where tested.")
    if p == "containerd":
        return ("extension", "containerd CRI, runc, CNI",
                "Configure RuntimeClass test-handler and an unknown handler control.")
    if p == "zones":
        return "bundled", "", "Six nodes in three zones with built-in networking. Requires topology labels."
    if p == "capacity":
        if i in (732, 733):
            return "bundled", "", "2 GiB bundled nodes to reach quota validation."
        return ("fixture", "containerd CRI, runc, CNI in the recorded run",
                "Built-in HPA on 2 vCPU, 2.5 GiB nodes. Retest at equal capacity with crun to establish a bundled pass.")
    if p == "infrastructure":
        if any(start <= i < start + 4 for start in (2089, 2126, 2163, 2200, 2237, 2313)):
            return ("fixture", "Local SELinux PV worker restart",
                    "Use an isolated enforcing worker with container-selinux and a dedicated local filesystem "
                    "or directory provisioned as container_file_t. SSH must stop and start the actual agent "
                    "via kubelet.service. Verify the new PID, heartbeat, replacement label, access and cleanup.")
        if i in (2093, 2130, 2167, 2204, 2241, 2317):
            return ("fixture", "Local PV worker restart",
                    "Use isolated SSH workers with kubelet.service controlling the actual node agent. "
                    "Verify a new PID and heartbeat, then read back the original bytes from the same Pod.")
        if i in (1552, 1553, 1554):
            return ("fixture", "Default CSI worker restart",
                    "Use isolated SSH workers with a default CSI class and kubelet.service controlling the actual "
                    "node agent. Verify a new PID and heartbeat, data recovery or UID mount removal after deletion.")
        if i == 2679:
            return "fixture", "Kind and CSI", "Requires static Pod manifests and control over kubelet shutdown."
        return ("fixture", "",
                "Needs a separately restartable kubelet and SSH. The native node agent is integrated.")
    if p == "unsupported":
        if i == 1536:
            # empty_dir.go passes nil to createEmptyDirModePod for the default control.
            return "bundled", "", "Check mode 0777 on Linux with emptyDir.mode omitted. Explicit modes require feature support."
        if 2360 <= i <= 2363 or 2423 <= i <= 2426:
            return ("fixture", "External NFS provisioner, dedicated export and SELinux worker",
                    "Verify the upstream external provisioner, dedicated RWOP export and node registration. "
                    "Require SSH, a restartable worker, label and protocol checks and real NFS readback.")
        if 1997 <= i <= 2000:
            return ("fixture", "Registered iSCSI LUN",
                    "Isolate the privileged target Pod. Verify the node initiator session, LUN and filesystem "
                    "registration, enforcing worker restart over SSH, labels, data, unmount and logout.")
        if 2050 <= i <= 2053:
            return ("fixture", "Registered local ext4 device",
                    "Require an isolated enforcing worker and SSH to kubelet.service. Provision only the "
                    "new disposable loop device as ext4 and register its filesystem UUID against the PV UID. "
                    "Verify the real device mount, worker restart, replacement labels, data and teardown.")
        if i in (2064, 2065):
            # Neither consumer mounts the loop device as a filesystem.
            return ("fixture", "Disposable loop device",
                    "Require a Bound local Filesystem claim. Prove a volumeDevices mode mismatch or a Running "
                    "consumer with no references and no device or mount artifacts. Never format the loop device.")
        if i == 2577:
            return ("fixture", "NFS server Pod",
                    "Require the upstream NFS server, an Available PV and lastPhaseTransitionTime. "
                    "This control creates no PVC or client mount.")
        if i in (2328, 2391):
            # volumemode.go creates only a claim. An idle provisioner also leaves it Pending.
            return ("extension", "External NFS provisioner",
                    "Verify rejection of block mode by the test provisioner with a matching ProvisioningFailed "
                    "event or driver log. Pending alone is insufficient.")
        if 1934 <= i <= 2012:
            return "feature", "iSCSI target and node initiator", "Requires in-tree iSCSI support. CSI uses another source."
        if 2328 <= i <= 2453 or 2573 <= i <= 2584:
            return "feature", "NFS server and node clients", "Requires in-tree NFS support. NFS CSI cannot substitute."
        if "FlexVolume" in row["requirement"]:
            return "feature", "FlexVolume executable", "Requires legacy node plugin discovery and lifecycle support."
        return "feature", "", "Requires the named product feature or storage mode. No plugin-only solution established."
    if p != "bundled":
        raise ValueError(f"no deployment classification for {p} at {i}")
    if i in (190, 223):
        return "extension", "External metrics APIService", "The test supplies the adapter. Verify aggregation and HPA support."
    if i in (224, 225):
        return "extension", "DNS Deployment and DNS autoscaler", "Case 225 also needs automatic node scaling."
    if 312 <= i <= 314:
        return "extension", "CoreDNS or kube-dns", "Requires a configurable, restartable DNS Deployment."
    if i in (334, 336, 337, 340):
        return "extension", "External LoadBalancer controller", "Verify UDP or cleanup finalizers as specified by the test."
    if i == 549:
        return "extension", "Image credential provider", "Configure the node credential executable and a private registry."
    if i == 99:
        return ("fixture", "kube-proxy",
                "Use --provider=local and disposable SSH guests with a supervised external kube-proxy. "
                "Check the nonempty ExternalIP list or InternalIP fallback. Verify a new PID, health on "
                "port 10256 and Service recovery on each target.")
    if i == 468:
        return "fixture", "kube-proxy", "Requires an independently managed proxy with the specified restart controls."
    if i == 429:
        return ("fixture", "kubelet and iptables kube-proxy",
                "Use a disposable SSH worker. Verify recovery of Service routing and KUBE-IPTABLES-HINT. "
                "The integrated proxy owns different chains.")
    if i == 467:
        return ("fixture", "Pod-managed API server",
                "The test requires deletable kube-apiserver Pods. Restarting the integrated host process "
                "checks Service recovery separately.")
    if i == 559:
        return ("fixture", "Standalone kubelet",
                "Requires Linux mount propagation and a kubelet process. The final namespace checks "
                "use pidof kubelet even when the Pod mount checks pass.")
    if i in (100, 294, 296):
        return "fixture", "", "Requires a separately deployed upstream component. See the test prerequisite."
    return "bundled", "", "Built-in path. Check the outcome and any workload, host or feature prerequisites."


def annotate(row):
    if nc.INVENTORY_SHA256 != INVENTORY:
        raise ValueError("review deployment requirements for the new inventory")
    setup, extensions, note = requirements(row)
    outcome = row["x86_64"]
    if row["id"] == "1534" and outcome == "passed":
        outcome = "unverified"
    # The pinned DRA and CSI profiles contain both driver-free controls
    # and plugin tests. Only the former have a bundled setup.
    verified = setup == "bundled" and outcome == "passed"
    return dict(row, bundled_pass="yes" if verified else "unproven", setup=setup,
                extensions=extensions, setup_note=note, assessed_outcome=outcome)
