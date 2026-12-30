package main

import (
	"context"
	"errors"
	"net"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/credentials/insecure"
	"google.golang.org/grpc/status"
	"google.golang.org/grpc/test/bufconn"
	"litek8s.test/csi-expansion-proxy/internal/csirpc"
)

type node struct{ csi.UnimplementedNodeServer }

func (node) NodeGetInfo(context.Context, *csi.NodeGetInfoRequest) (*csi.NodeGetInfoResponse, error) {
	return &csi.NodeGetInfoResponse{NodeId: "worker"}, nil
}

func dial(t *testing.T, server *grpc.Server, opts ...grpc.DialOption) *grpc.ClientConn {
	t.Helper()
	listener := bufconn.Listen(64 << 10)
	go server.Serve(listener)
	t.Cleanup(server.Stop)
	opts = append(opts, grpc.WithTransportCredentials(insecure.NewCredentials()),
		grpc.WithContextDialer(func(context.Context, string) (net.Conn, error) { return listener.Dial() }))
	conn, err := grpc.NewClient("passthrough:///test", opts...)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	return conn
}

func TestForwardAndInterrupt(t *testing.T) {
	backend := grpc.NewServer()
	csi.RegisterNodeServer(backend, node{})
	f := fixture{
		backend: dial(t, backend, grpc.WithDefaultCallOptions(grpc.ForceCodec(csirpc.RawProto{}))),
		control: t.TempDir(),
	}
	proxy := grpc.NewServer(grpc.ForceServerCodec(csirpc.RawProto{}), grpc.UnknownServiceHandler(f.serve))
	client := csi.NewNodeClient(dial(t, proxy))
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	info, err := client.NodeGetInfo(ctx, &csi.NodeGetInfoRequest{})
	if err != nil || info.GetNodeId() != "worker" {
		t.Fatalf("NodeGetInfo forwarding: %v, %v", info, err)
	}
	req := &csi.NodeExpandVolumeRequest{VolumeId: "test-volume"}
	if _, err := client.NodeExpandVolume(ctx, req); status.Code(err) != codes.Unavailable {
		t.Fatalf("expected first expansion to fail transiently, got %v", err)
	}
	retry, interrupt := context.WithCancel(ctx)
	defer interrupt()
	done := make(chan error, 1)
	go func() {
		_, err := client.NodeExpandVolume(retry, req)
		done <- err
	}()
	waitForSignal(t, ctx, f.control, "held")
	interrupt()
	if err := <-done; status.Code(err) != codes.Canceled {
		t.Fatalf("expected interrupted expansion, got %v", err)
	}
	waitForSignal(t, ctx, f.control, "interrupted")
}

func waitForSignal(t *testing.T, ctx context.Context, dir, name string) {
	t.Helper()
	tick := time.NewTicker(10 * time.Millisecond)
	defer tick.Stop()
	for {
		if _, err := os.Stat(filepath.Join(dir, name)); err == nil {
			return
		} else if !errors.Is(err, os.ErrNotExist) {
			t.Fatal(err)
		}
		select {
		case <-ctx.Done():
			t.Fatalf("timed out waiting for %s", name)
		case <-tick.C:
		}
	}
}
