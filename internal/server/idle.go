package server

import (
	"net"
	"sync"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/packet"
	"github.com/go-mysql-org/go-mysql/server"

	"github.com/Percona-Lab/FunDB/internal/sql"
)

// Most connections are idle most of the time. The protocol library gives each
// one about 100 KiB of buffers for as long as it is open. Here a connection has
// a small one, in which the next command arrives, and borrows the others while
// the command runs.

// patient is a connection that can wait for data. What has arrived but was not
// read yet is only in here, so that the packet.Conn above it can be exchanged
// between two commands.
type patient struct {
	net.Conn
	early   [512]byte // enough for most commands
	at, end int

	in, out int64 // bytes, not counted yet
}

// wait returns when there is something to read.
func (p *patient) wait() error {
	for p.at == p.end {
		n, err := p.Conn.Read(p.early[:])
		p.in += int64(n)
		p.at, p.end = 0, n
		if n == 0 && err != nil {
			return err
		}
	}
	return nil
}

// opensCursor tells whether the command that has begun to arrive executes a prepared
// statement with a cursor, or may do so.
func (p *patient) opensCursor() bool {
	const kind, flags = 4, 9
	b := p.early[p.at:p.end]
	return len(b) <= kind || b[kind] == mysql.COM_STMT_EXECUTE && (len(b) <= flags || b[flags] != 0)
}

func (p *patient) Read(b []byte) (int, error) {
	if p.at == p.end {
		if len(b) >= len(p.early) {
			n, err := p.Conn.Read(b)
			p.in += int64(n)
			return n, err
		}
		if err := p.wait(); err != nil {
			return 0, err
		}
	}
	n := copy(b, p.early[p.at:p.end])
	p.at += n
	return n, nil
}

func (p *patient) Write(b []byte) (int, error) {
	n, err := p.Conn.Write(b)
	p.out += int64(n)
	return n, err
}

// buffers has packet.Conns without a connection. They write to a buffer and read
// directly from their connection, which is a patient.
var buffers = sync.Pool{New: func() any {
	c := packet.NewTLSConn(nil) // the one that does not buffer what it reads
	c.EnableWriteBuffering(packet.DefaultBufferSize)
	return c
}}

// lean handles the commands of a connection.
type lean struct {
	conn *server.Conn
	wire *patient
	idle *packet.Conn // has no buffers, for the time between commands
	// count is told how many bytes came and went.
	count func(in, out int64)
	// cursor is told before a command whether it is to leave its result for later.
	cursor func(bool)
}

// newLean returns nil if the connection has to keep its buffers.
func newLean(c *server.Conn) *lean {
	if c.Compression != mysql.MYSQL_COMPRESS_NONE {
		return nil // there is more state in its packet.Conn
	}
	l := &lean{conn: c, wire: &patient{Conn: c.Conn.Conn}}
	l.idle = &packet.Conn{Conn: l.wire}
	c.Conn = l.idle
	return l
}

// handle waits for a command and runs it.
func (l *lean) handle() error {
	if err := l.wire.wait(); err != nil {
		l.conn.Close()
		return err
	}
	l.cursor(l.wire.opensCursor())
	b := buffers.Get().(*packet.Conn)
	b.Conn, b.MaxAllowedPacket = l.wire, sql.MaxAllowedPacket
	l.conn.Conn = b
	defer func() {
		l.count(l.wire.in, l.wire.out)
		l.wire.in, l.wire.out = 0, 0
	}()
	// After an error, and after COM_QUIT, the buffers may contain something.
	if err := l.conn.HandleCommand(); err != nil || l.conn.Conn != b {
		return err
	}
	l.conn.Conn, b.Conn = l.idle, nil
	buffers.Put(b)
	return nil
}
