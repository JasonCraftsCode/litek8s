package main

import (
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

func listener(t *testing.T) *net.TCPListener {
	t.Helper()
	l, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { l.Close() })
	if err := l.SetDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	return l
}

func tunnel(t *testing.T, upstream string) string {
	t.Helper()
	l := listener(t)
	done := make(chan struct{})
	go func() {
		defer close(done)
		c, err := l.AcceptTCP()
		if err != nil {
			t.Error(err)
			return
		}
		forward(c, upstream)
	}()
	t.Cleanup(func() {
		select {
		case <-done:
		case <-time.After(6 * time.Second):
			t.Error("forwarder did not exit")
		}
	})
	return l.Addr().String()
}

func TestTLSIsEndToEnd(t *testing.T) {
	origin := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.TLS == nil || r.RequestURI != "/metrics" || r.Header.Get("Authorization") != "Bearer test" {
			t.Error("request changed")
		}
		w.WriteHeader(http.StatusForbidden)
		io.WriteString(w, "denied")
	}))
	defer origin.Close()
	client := origin.Client()
	client.Timeout = 5 * time.Second
	req, err := http.NewRequest("GET", "https://"+tunnel(t, origin.Listener.Addr().String())+"/metrics", nil)
	if err != nil {
		t.Fatal(err)
	}
	req.Close = true
	req.Header.Set("Authorization", "Bearer test")
	resp, err := client.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(resp.Body)
	if err != nil || resp.StatusCode != http.StatusForbidden || string(data) != "denied" || !resp.TLS.PeerCertificates[0].Equal(origin.Certificate()) {
		t.Fatalf("unexpected response %d %q %v", resp.StatusCode, data, err)
	}
}

func TestHalfClosePreservesReply(t *testing.T) {
	l := listener(t)
	c, err := net.DialTimeout("tcp4", tunnel(t, l.Addr().String()), 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(5 * time.Second))
	server, err := l.AcceptTCP()
	if err != nil {
		t.Fatal(err)
	}
	defer server.Close()
	server.SetDeadline(time.Now().Add(5 * time.Second))
	io.WriteString(c, "request")
	c.(*net.TCPConn).CloseWrite()
	if got, err := io.ReadAll(server); err != nil || string(got) != "request" {
		t.Fatalf("request %q %v", got, err)
	}
	io.WriteString(server, "reply")
	server.CloseWrite()
	if got, err := io.ReadAll(c); err != nil || string(got) != "reply" {
		t.Fatalf("reply %q %v", got, err)
	}
}
