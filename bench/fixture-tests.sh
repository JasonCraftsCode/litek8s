#!/usr/bin/env bash
# Compile only the requested fixture into the library test harness. Keep Cargo
# unprivileged even when the mount tests need a private Linux mount namespace.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
runner=()
case ${1:-} in
    mounts)
        [[ $(uname -s) == Linux ]] || { echo "Mount tests require Linux" >&2; exit 1; }
        if ((EUID != 0)); then runner=(sudo -n); fi
        runner+=(unshare --mount --propagation private)
        tests=(
            kube::agent::crun::image_volume::tests::image_volume_linux_mount_lifecycle
            kube::agent::csi::subpath::tests::csi_subpath_bind_pins_inode_and_cleans_up
        )
        ;;
    local-media)
        [[ $(uname -s) == Linux ]] || { echo "Local media tests require Linux" >&2; exit 1; }
        : "${LITEK8S_MEDIA_SCRATCH:?Set the disposable guest scratch mount}"
        if ((EUID != 0)); then runner=(sudo -n); fi
        runner+=(unshare --mount --propagation private env "LITEK8S_MEDIA_SCRATCH=$LITEK8S_MEDIA_SCRATCH")
        tests=(
            kube::agent::local_media::tests::raw_lifecycle
            kube::agent::local_media::tests::filesystem_lifecycle
            kube::agent::local_media::tests::filesystem_refusals
            kube::agent::local_media::tests::preformatted_control
            kube::agent::local_media::tests::online_growth
        )
        ;;
    iscsi)
        [[ $(uname -s) == Linux ]] || { echo "iSCSI tests require Linux" >&2; exit 1; }
        : "${LITEK8S_ISCSI_GRANT:?Set the disposable filesystem registration path}"
        if ((EUID != 0)); then runner=(sudo -n); fi
        runner+=(unshare --mount --propagation private env "LITEK8S_ISCSI_GRANT=$LITEK8S_ISCSI_GRANT")
        tests=(kube::agent::iscsi::native_iscsi_publication_lifecycle)
        ;;
    nfs)
        [[ $(uname -s) == Linux ]] || { echo "NFS tests require Linux" >&2; exit 1; }
        : "${LITEK8S_NFS_SERVER:?Set the disposable server IPv4 address}"
        : "${LITEK8S_NFS_PATH:?Set a dedicated writable export path for both versions}"
        if ((EUID != 0)); then runner=(sudo -n); fi
        runner+=(unshare --mount --propagation private env
            "LITEK8S_NFS_SERVER=$LITEK8S_NFS_SERVER" "LITEK8S_NFS_PATH=$LITEK8S_NFS_PATH")
        tests=(kube::agent::nfs::native_nfs_publication_lifecycle)
        ;;
    etcd)
        : "${LITEK8S_REWRITE_FIXTURE_DIR:?Run bench/etcd-encryption-e2e.sh encrypted}"
        : "${LITEK8S_REWRITE_FIXTURE_PORT:?Missing disposable etcd port}"
        tests=(
            kube::etcd::migration::tests::rewrite_is_fenced_after_first_replacement
            kube::etcd::migration::tests::rewrite_preserves_event_authority_during_fencing_and_archive_import
            kube::etcd::migration::tests::rewrite_reports_an_oversized_event_pair_without_changing_either_row
        )
        ;;
    *) echo "usage: $0 mounts|local-media|iscsi|nfs|etcd" >&2; exit 2 ;;
esac

# Pass --cfg to this test crate only, without rebuilding its dependencies.
binary=$("$root/dev/cargo" rustc --locked --manifest-path "$root/Cargo.toml" \
    --lib --profile test --message-format=json-render-diagnostics -- --cfg "litek8s_fixture=\"$1\"" |
    jq -er 'select(.profile.test and .executable) | .executable')

# libtest exits successfully when a filter matches nothing or an ignored test.
export RUST_MIN_STACK=${RUST_MIN_STACK:-8388608}
"${runner[@]}" "$binary" --test-threads=1 --color never --exact "${tests[@]}" |
    awk -v expected="${#tests[@]}" '
        { print }
        /^test result: ok\./ { passed = $4 }
        END {
            if (passed != expected) {
                print "Expected " expected " passing fixture tests" > "/dev/stderr"
                exit 1
            }
        }'
