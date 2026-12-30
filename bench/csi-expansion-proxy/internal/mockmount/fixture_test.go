package mockmount

import (
	"context"
	"fmt"
	"path/filepath"
	"testing"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/proto"
)

func TestForwardThenMount(t *testing.T) {
	var actions []string
	f := Fixture{driver: "csi-mock-test", mount: func(source, target, group string) error {
		actions = append(actions, "mount "+group)
		return nil
	}, unmount: func(source, target string) error {
		actions = append(actions, "unmount")
		return nil
	}}
	id := "volume1"
	stage := f.stagePath(id)
	target := "/var/lib/kubelet/pods/pod-1/volumes/kubernetes.io~csi/pvc-test/mount"
	cap := &csi.VolumeCapability{AccessType: &csi.VolumeCapability_Mount{Mount: &csi.VolumeCapability_MountVolume{VolumeMountGroup: "1234"}}}
	stageReq := &csi.NodeStageVolumeRequest{VolumeId: id, StagingTargetPath: stage, VolumeCapability: cap}
	publish := &csi.NodePublishVolumeRequest{VolumeId: id, StagingTargetPath: stage, TargetPath: target, VolumeCapability: cap}
	call := func(method string, req proto.Message, code codes.Code) error {
		t.Helper()
		b, err := proto.Marshal(req)
		if err != nil {
			t.Fatal(err)
		}
		return f.Handle(context.Background(), "/csi.v1.Node/"+method, b, func() error {
			actions = append(actions, method)
			return status.Error(code, "upstream")
		})
	}
	for _, code := range []codes.Code{codes.DeadlineExceeded, codes.InvalidArgument} {
		if err := call("NodeStageVolume", stageReq, code); status.Code(err) != code {
			t.Fatalf("lost stage failure %v", err)
		}
	}
	if err := call("NodeStageVolume", stageReq, codes.OK); err != nil {
		t.Fatal(err)
	}
	if err := call("NodePublishVolume", publish, codes.Internal); status.Code(err) != codes.Internal {
		t.Fatal(err)
	}
	for range 2 {
		if err := call("NodePublishVolume", publish, codes.OK); err != nil {
			t.Fatal(err)
		}
	}
	if err := call("NodeUnpublishVolume", &csi.NodeUnpublishVolumeRequest{VolumeId: id, TargetPath: target}, codes.OK); err != nil {
		t.Fatal(err)
	}
	if err := call("NodeUnstageVolume", &csi.NodeUnstageVolumeRequest{VolumeId: id, StagingTargetPath: stage}, codes.OK); err != nil {
		t.Fatal(err)
	}
	want := "[NodeStageVolume NodeStageVolume NodeStageVolume NodePublishVolume NodePublishVolume mount 1234 NodePublishVolume unmount NodeUnpublishVolume NodeUnstageVolume]"
	if fmt.Sprint(actions) != want {
		t.Fatalf("unexpected lifecycle %v", actions)
	}
}

func TestOnlyMockPodFilesystemTargets(t *testing.T) {
	good := "/var/lib/kubelet/pods/pod-1/volumes/kubernetes.io~csi/pvc-test/mount"
	if !validTarget(good) {
		t.Fatal(good)
	}
	for _, path := range []string{"", filepath.Dir(good), good + "/child", "/var/lib/kubelet/pods/pod-1/volumes/other/pvc-test/mount"} {
		if validTarget(path) {
			t.Fatalf("unexpected fixture target %s", path)
		}
	}
}

func TestFailedDetachKeepsThePublication(t *testing.T) {
	const target = "/var/lib/kubelet/pods/pod-1/volumes/kubernetes.io~csi/pvc-test/mount"
	f := New("csi-mock-test", "/data", nil, func(string, string) error { return fmt.Errorf("busy") })
	f.targets, f.volume, f.staged = map[string]bool{target: true}, "volume1", true
	forward := func() error { t.Fatal("upstream must not remove a still mounted publication"); return nil }
	req, err := proto.Marshal(&csi.NodeUnpublishVolumeRequest{VolumeId: f.volume, TargetPath: target})
	if err != nil {
		t.Fatal(err)
	}
	if err := f.Handle(context.Background(), "/csi.v1.Node/NodeUnpublishVolume", req, forward); status.Code(err) != codes.Internal || !f.targets[target] {
		t.Fatalf("expected failed detach to keep the mount: %v %v", err, f.targets)
	}
}

func TestPublishNeedsSuccessfulStageForSameVolume(t *testing.T) {
	f := New("csi-mock-test", "/data", nil, nil)
	publish := &csi.NodePublishVolumeRequest{VolumeId: "vol", StagingTargetPath: f.stagePath("vol"), TargetPath: "/var/lib/kubelet/pods/pod-1/volumes/kubernetes.io~csi/pvc-test/mount",
		VolumeCapability: &csi.VolumeCapability{AccessType: &csi.VolumeCapability_Mount{Mount: &csi.VolumeCapability_MountVolume{}}}}
	forward := func() error { t.Fatal("invalid publication reached the mock"); return nil }
	reject := func() {
		t.Helper()
		b, err := proto.Marshal(publish)
		if err != nil {
			t.Fatal(err)
		}
		if err := f.Handle(context.Background(), "/csi.v1.Node/NodePublishVolume", b, forward); status.Code(err) != codes.FailedPrecondition {
			t.Fatal(err)
		}
	}
	reject()
	f.volume, f.staged = "other", true
	reject()
	f.volume = "vol"
	publish.StagingTargetPath = f.stagePath("other")
	reject()
}
