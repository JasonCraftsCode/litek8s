// A single-volume test fixture for the embedded Kubernetes CSI mock.
// The upstream driver still owns every RPC and fault injection. Add a
// real, disposable filesystem publication only after the driver accepts it.
package mockmount

import (
	"context"
	"crypto/sha256"
	"fmt"
	"log"
	"path/filepath"
	"regexp"
	"slices"
	"sync"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/proto"
)

const Plugins = "/var/lib/kubelet/plugins"

var podTarget = regexp.MustCompile(`^/var/lib/kubelet/pods/[a-zA-Z0-9-]+/volumes/kubernetes\.io~csi/[a-z0-9][a-z0-9.-]*/mount$`)

func validTarget(path string) bool {
	return podTarget.MatchString(path) && filepath.Clean(path) == path
}

type Fixture struct {
	driver, source string
	mount          func(source, target, group string) error
	unmount        func(source, target string) error
	mu             sync.Mutex
	volume         string
	targets        map[string]bool
	flags          []string
	Stage          func(source string, flags []string) error
	Unstage        func(source string) error
	staged         bool
}

// New binds one mock driver to one disposable volume on one guest.
func New(driver, source string, mount func(string, string, string) error, unmount func(string, string) error) *Fixture {
	return &Fixture{driver: driver, source: source, mount: mount, unmount: unmount}
}

func (f *Fixture) stagePath(id string) string {
	return filepath.Join(Plugins, "kubernetes.io/csi", f.driver, fmt.Sprintf("%x", sha256.Sum256([]byte(id))), "globalmount")
}

// Handle preserves the upstream status and coordinates publication with the node.
func (f *Fixture) Handle(ctx context.Context, method string, b []byte, forward func() error) error {
	var msg proto.Message
	switch method {
	case "/csi.v1.Node/NodeStageVolume":
		msg = &csi.NodeStageVolumeRequest{}
	case "/csi.v1.Node/NodePublishVolume":
		msg = &csi.NodePublishVolumeRequest{}
	case "/csi.v1.Node/NodeUnpublishVolume":
		msg = &csi.NodeUnpublishVolumeRequest{}
	case "/csi.v1.Node/NodeUnstageVolume":
		msg = &csi.NodeUnstageVolumeRequest{}
	default:
		return forward()
	}
	if err := proto.Unmarshal(b, msg); err != nil {
		return status.Error(codes.InvalidArgument, "invalid CSI request")
	}
	f.mu.Lock()
	defer f.mu.Unlock()
	if err := ctx.Err(); err != nil {
		return status.FromContextError(err).Err()
	}
	id := msg.(interface{ GetVolumeId() string }).GetVolumeId()
	if id == "" || (f.volume != "" && id != f.volume) {
		return status.Error(codes.FailedPrecondition, "expected one fixture volume")
	}
	if stage, ok := msg.(interface{ GetStagingTargetPath() string }); ok && stage.GetStagingTargetPath() != f.stagePath(id) {
		return status.Error(codes.FailedPrecondition, "unexpected fixture staging path")
	}
	var group string
	var flags []string
	switch req := msg.(type) {
	case *csi.NodeStageVolumeRequest:
		if req.GetVolumeCapability().GetMount() == nil {
			return status.Error(codes.InvalidArgument, "filesystem stage required")
		}
		flags = req.GetVolumeCapability().GetMount().GetMountFlags()
		group = req.GetVolumeCapability().GetMount().GetVolumeMountGroup()
	case *csi.NodePublishVolumeRequest:
		if !f.staged || !validTarget(req.TargetPath) || req.Readonly || req.GetVolumeCapability().GetMount() == nil {
			return status.Error(codes.FailedPrecondition, "expected a staged writable Pod volume")
		}
		flags = req.GetVolumeCapability().GetMount().GetMountFlags()
		group = req.GetVolumeCapability().GetMount().GetVolumeMountGroup()
	case *csi.NodeUnpublishVolumeRequest:
		// The embedded driver removes the target directory during unpublish.
		// Detach our own mount first so the driver cannot remove volume data.
		if !validTarget(req.TargetPath) {
			return status.Error(codes.FailedPrecondition, "unexpected unpublish target")
		}
		if f.targets[req.TargetPath] {
			if err := f.unmount(f.source, req.TargetPath); err != nil {
				return status.Errorf(codes.Internal, "unmount: %v", err)
			}
			log.Printf("detached %s", req.TargetPath)
			delete(f.targets, req.TargetPath)
		}
	case *csi.NodeUnstageVolumeRequest:
		if len(f.targets) != 0 {
			return status.Error(codes.FailedPrecondition, "fixture still published")
		}
	}
	if _, ok := msg.(interface{ GetVolumeCapability() *csi.VolumeCapability }); ok && f.staged && !slices.Equal(flags, f.flags) {
		return status.Error(codes.FailedPrecondition, "mount flags changed without unstage")
	}
	err := forward()
	log.Printf("%s group=%q flags=%q upstream=%s", method, group, flags, status.Code(err))
	if err != nil {
		return err
	}
	switch req := msg.(type) {
	case *csi.NodeStageVolumeRequest:
		if !f.staged && f.Stage != nil {
			if err := f.Stage(f.source, flags); err != nil {
				return status.Errorf(codes.Internal, "stage: %v", err)
			}
		}
		f.flags = slices.Clone(flags)
		f.volume = id
		f.staged = true
	case *csi.NodePublishVolumeRequest:
		if !f.targets[req.TargetPath] {
			if err := f.mount(f.source, req.TargetPath, group); err != nil {
				return status.Errorf(codes.Internal, "mount: %v", err)
			}
			if f.targets == nil {
				f.targets = make(map[string]bool)
			}
			f.targets[req.TargetPath] = true
			log.Printf("published %s at %s", f.source, req.TargetPath)
		}
	case *csi.NodeUnstageVolumeRequest:
		if f.staged && f.Unstage != nil {
			if err := f.Unstage(f.source); err != nil {
				return status.Errorf(codes.Internal, "unstage: %v", err)
			}
		}
		f.staged = false
	}
	return nil
}
