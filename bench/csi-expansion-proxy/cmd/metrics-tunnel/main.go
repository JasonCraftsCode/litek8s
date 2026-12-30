// Command metrics-tunnel exposes the integrated control plane through
// Kubernetes Pod port-forward in a disposable Spec 13a guest. It never
// terminates TLS, handles credentials or produces HTTP responses.
package main

import (
	"io"
	"log"
	"net"
	"net/netip"
	"os"
	"time"
)

func main() {
	if len(os.Args) != 2 {
		log.Fatal("expected one private guest API IPv4 address")
	}
	ip, err := netip.ParseAddr(os.Args[1])
	if err != nil || !ip.Is4() || !ip.IsPrivate() {
		log.Fatal("expected a private guest IPv4 address")
	}
	upstream := netip.AddrPortFrom(ip, 6443).String()
	listener, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1), Port: 10257})
	if err != nil {
		log.Fatal(err)
	}
	log.Printf("forwarding %s to %s", listener.Addr(), upstream)
	slots := make(chan struct{}, 16)
	for {
		client, err := listener.AcceptTCP()
		if err != nil {
			log.Fatal(err)
		}
		select {
		case slots <- struct{}{}:
			go func() {
				defer func() { <-slots }()
				forward(client, upstream)
			}()
		default:
			client.Close()
		}
	}
}

func forward(client *net.TCPConn, upstream string) {
	defer client.Close()
	conn, err := net.DialTimeout("tcp4", upstream, 5*time.Second)
	if err != nil {
		log.Print(err)
		return
	}
	defer conn.Close()
	server := conn.(*net.TCPConn)
	deadline := time.Now().Add(5 * time.Minute)
	client.SetDeadline(deadline)
	server.SetDeadline(deadline)
	sent := make(chan int64, 1)
	go func() {
		n, err := io.Copy(server, client)
		if err != nil {
			log.Printf("request stream: %v", err)
		}
		server.CloseWrite()
		sent <- n
	}()
	n, err := io.Copy(client, server)
	client.CloseWrite()
	client.CloseRead()
	log.Printf("sent=%d received=%d error=%v", <-sent, n, err)
}
