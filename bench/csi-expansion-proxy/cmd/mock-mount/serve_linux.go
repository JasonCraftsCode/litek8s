package main

import (
	"fmt"
	"log"
	"net"
	"os"
	"os/signal"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"syscall"

	"google.golang.org/grpc"
	"google.golang.org/grpc/credentials/insecure"
	"litek8s.test/csi-expansion-proxy/internal/csirpc"
	"litek8s.test/csi-expansion-proxy/internal/mockmount"
)

func bindVolume(source, target, group string) error {
	// Only cover an empty target created by this node for the mock.
	if path, err := filepath.EvalSymlinks(target); err != nil || path != target {
		return fmt.Errorf("unexpected mount target")
	}
	mounts, err := os.ReadFile("/proc/self/mountinfo")
	if err != nil {
		return err
	}
	for _, line := range strings.Split(string(mounts), "\n") {
		fields := strings.Fields(line)
		if len(fields) > 4 && fields[4] == target {
			return fmt.Errorf("target already mounted")
		}
	}
	entries, err := os.ReadDir(target)
	if err != nil || len(entries) != 0 {
		return fmt.Errorf("expected empty mount target")
	}
	if group != "" {
		gid, err := strconv.ParseUint(group, 10, 31)
		if err != nil {
			return err
		}
		if err := os.Chown(source, -1, int(gid)); err != nil {
			return err
		}
		if err := os.Chmod(source, os.ModeSetgid|0770); err != nil {
			return err
		}
	}
	return syscall.Mount(source, target, "", syscall.MS_BIND, "")
}

func detachVolume(source, target string) error {
	if path, err := filepath.EvalSymlinks(target); err != nil || path != target {
		return fmt.Errorf("unexpected unmount target")
	}
	src, err := os.Stat(source)
	if err != nil {
		return err
	}
	dst, err := os.Stat(target)
	if err != nil {
		return err
	}
	if !os.SameFile(src, dst) {
		return fmt.Errorf("published directory identity changed")
	}
	return syscall.Unmount(target, 0)
}

var mockName = regexp.MustCompile(`^csi-mock-[a-z0-9][a-z0-9.-]*$`)

func main() {
	syscall.Umask(0077)
	if len(os.Args) != 2 || !mockName.MatchString(os.Args[1]) {
		log.Fatal("expected the unique csi-mock-... driver name")
	}
	dir := filepath.Join(mockmount.Plugins, os.Args[1])
	if path, err := filepath.EvalSymlinks(dir); err != nil || path != dir {
		log.Fatal("expected a canonical plugin directory")
	}
	socket := filepath.Join(dir, "upstream.sock")
	info, err := os.Lstat(socket)
	if err != nil || info.Mode()&os.ModeSocket == 0 {
		log.Fatal("expected the embedded mock socket")
	}
	backend, err := grpc.NewClient("unix://"+socket, grpc.WithTransportCredentials(insecure.NewCredentials()), grpc.WithDefaultCallOptions(grpc.ForceCodec(csirpc.RawProto{})))
	if err != nil {
		log.Fatal(err)
	}
	defer backend.Close()
	source, err := os.MkdirTemp("/var/tmp", "spec13a-volume-")
	if err != nil {
		log.Fatal(err)
	}
	f := mockmount.New(os.Args[1], source, bindVolume, detachVolume)
	listener, err := net.Listen("unix", filepath.Join(dir, "csi.sock"))
	if err != nil {
		log.Fatal(err)
	}
	defer listener.Close()
	server := grpc.NewServer(grpc.ForceServerCodec(csirpc.RawProto{}), grpc.UnknownServiceHandler(func(_ any, s grpc.ServerStream) error {
		method, _ := grpc.MethodFromServerStream(s)
		var req, res []byte
		if err := s.RecvMsg(&req); err != nil {
			return err
		}
		if err := f.Handle(s.Context(), method, req, func() error {
			return backend.Invoke(s.Context(), method, &req, &res)
		}); err != nil {
			return err
		}
		return s.SendMsg(&res)
	}))
	log.Printf("fixture for %s with disposable backing %s", os.Args[1], source)
	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGINT, syscall.SIGTERM)
	go func() { <-stop; server.GracefulStop() }()
	if err := server.Serve(listener); err != nil {
		log.Fatal(err)
	}
}
