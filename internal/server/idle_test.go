package server

import (
	"bytes"
	"net"
	"testing"

	"github.com/go-mysql-org/go-mysql/packet"
)

// TestPatient sends packets in pieces of all kinds and reads each through other
// buffers, as commands are when a client does not wait for the results.
func TestPatient(t *testing.T) {
	sizes := []int{1, 3, 100, 507, 508, 509, 512, 513, 1020, 4096, 16380, 16384, 16385, 70000, 1, 2, 100000, 5}
	var all []byte
	for i, n := range sizes {
		all = append(all, byte(n), byte(n>>8), byte(n>>16), 0)
		all = append(all, bytes.Repeat([]byte{byte(i + 1)}, n)...)
	}
	for _, piece := range []int{1, 5, 511, 512, 513, 20000, len(all)} {
		a, b := net.Pipe()
		go func() {
			defer a.Close()
			for rest := all; len(rest) > 0; {
				n := min(piece, len(rest))
				if _, err := a.Write(rest[:n]); err != nil {
					return
				}
				rest = rest[n:]
			}
		}()
		p := &patient{Conn: b}
		for i, n := range sizes {
			if err := p.wait(); err != nil {
				t.Fatal(err)
			}
			c := buffers.Get().(*packet.Conn)
			c.Conn = p
			got, err := c.ReadPacket()
			if err != nil || !bytes.Equal(got, bytes.Repeat([]byte{byte(i + 1)}, n)) {
				t.Fatalf("pieces of %d, packet %d: %d of %d bytes, %v", piece, i, len(got), n, err)
			}
			c.ResetSequence()
			buffers.Put(c)
		}
		if err := p.wait(); err == nil {
			t.Fatal("something is left")
		}
	}
}
