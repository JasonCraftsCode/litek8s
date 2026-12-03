// The pinned hostpath driver publishes directories and validates expansion.
// This fixture proxy gives that driver one real, growable ext4 backing
// filesystem and injects a transient failure and an interrupted RPC.
package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"log"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"sync"
	"sync/atomic"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/credentials/insecure"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/proto"
)

const expandMethod = "/csi.v1.Node/NodeExpandVolume"

// CSI uses unary protobuf messages. Forward them unchanged, decoding only
// the one RPC where the fixture acts on the backing filesystem.
type rawProto struct{}

func (rawProto) Name() string                      { return "proto" }
func (rawProto) Marshal(value any) ([]byte, error) { return *value.(*[]byte), nil }
func (rawProto) Unmarshal(data []byte, value any) error {
	*value.(*[]byte) = append([]byte(nil), data...)
	return nil
}

type fixture struct {
	backend  *grpc.ClientConn
	control  string
	image    string
	device   string
	attempts atomic.Uint64
	growth   sync.Mutex
}

func (f *fixture) serve(_ any, stream grpc.ServerStream) error {
	method, _ := grpc.MethodFromServerStream(stream)
	var request, response []byte
	if err := stream.RecvMsg(&request); err != nil {
		return err
	}
	ctx := stream.Context()
	if method == expandMethod {
		if err := f.gate(ctx); err != nil {
			return err
		}
	}
	if err := f.backend.Invoke(ctx, method, &request, &response); err != nil {
		return err
	}
	if method == expandMethod {
		var expand csi.NodeExpandVolumeRequest
		if err := proto.Unmarshal(request, &expand); err != nil {
			return status.Error(codes.InvalidArgument, "invalid fixture expansion request")
		}
		if err := f.grow(ctx, expand.GetCapacityRange().GetRequiredBytes()); err != nil {
			return status.Errorf(codes.Internal, "grow fixture filesystem: %v", err)
		}
	}
	return stream.SendMsg(&response)
}

func (f *fixture) gate(ctx context.Context) error {
	attempt := f.attempts.Add(1)
	log.Printf("NodeExpandVolume attempt %d", attempt)
	_, err := os.Stat(filepath.Join(f.control, "release"))
	if err == nil {
		return nil
	}
	if !errors.Is(err, os.ErrNotExist) {
		return status.Error(codes.Internal, "cannot read expansion gate")
	}
	if attempt == 1 {
		return status.Error(codes.Unavailable, "fixture injected a transient failure")
	}
	if err := os.WriteFile(filepath.Join(f.control, "held"), nil, 0600); err != nil {
		return status.Error(codes.Internal, "cannot record held expansion")
	}
	<-ctx.Done()
	if err := os.WriteFile(filepath.Join(f.control, "interrupted"), nil, 0600); err != nil {
		log.Printf("record interrupted expansion: %v", err)
	}
	return status.FromContextError(ctx.Err()).Err()
}

func (f *fixture) grow(ctx context.Context, size int64) error {
	f.growth.Lock()
	defer f.growth.Unlock()
	if err := ctx.Err(); err != nil {
		return err
	}
	if size < 64<<20 || size > 512<<20 {
		return fmt.Errorf("capacity %d outside fixture range", size)
	}
	info, err := os.Stat(f.image)
	if err != nil {
		return err
	}
	if info.Size() > size {
		return fmt.Errorf("capacity %d is smaller than existing image", size)
	}
	if err := os.Truncate(f.image, size); err != nil {
		return err
	}
	for _, args := range [][]string{{"losetup", "--set-capacity", f.device}, {"resize2fs", f.device}} {
		if out, err := exec.CommandContext(ctx, args[0], args[1:]...).CombinedOutput(); err != nil {
			return fmt.Errorf("%s: %w: %s", args[0], err, out)
		}
	}
	return os.WriteFile(filepath.Join(f.control, "grown"), nil, 0600)
}

func main() {
	var f fixture
	socket := flag.String("listen", "", "Unix socket published to the node and sidecars")
	backend := flag.String("backend", "", "hostpath driver's Unix socket")
	flag.StringVar(&f.control, "control", "", "directory holding fixture restart signals")
	flag.StringVar(&f.image, "image", "", "loopback filesystem image")
	flag.StringVar(&f.device, "device", "", "loop device backing the live fixture")
	flag.Parse()
	if *socket == "" || *backend == "" || f.control == "" || f.image == "" || f.device == "" {
		log.Fatal("listen, backend, control, image and device are required")
	}

	conn, err := grpc.NewClient("unix://"+*backend,
		grpc.WithTransportCredentials(insecure.NewCredentials()),
		grpc.WithDefaultCallOptions(grpc.ForceCodec(rawProto{})))
	if err != nil {
		log.Fatal(err)
	}
	defer conn.Close()
	f.backend = conn
	listener, err := net.Listen("unix", *socket)
	if err != nil {
		log.Fatal(err)
	}
	defer listener.Close()
	server := grpc.NewServer(grpc.ForceServerCodec(rawProto{}), grpc.UnknownServiceHandler(f.serve))
	log.Fatal(server.Serve(listener))
}
