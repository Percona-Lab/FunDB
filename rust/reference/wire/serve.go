package main

import (
	"net"
	"sync"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/packet"
	"github.com/go-mysql-org/go-mysql/server"
	"github.com/go-mysql-org/go-mysql/stmt"
)

// The row of sysbench's point select: a CHAR(120).
var text = []byte("08566691963-88624912351-16662227201-46648573979-64646226163-77505759394-75470094713-41097360717-15161106334-50535565977")

var field = func() *mysql.Field {
	f := &mysql.Field{Schema: []byte("sbtest"), Table: []byte("sbtest1"), OrgTable: []byte("sbtest1"), Name: []byte("c"), OrgName: []byte("c"),
		Charset: 255, ColumnLength: 480, Type: mysql.MYSQL_TYPE_STRING, Flag: mysql.NOT_NULL_FLAG}
	f.Data = f.Dump()
	return f
}()

// handler answers like internal/sql, which encodes rows by itself.
type handler struct{ server.EmptyHandler }

func (handler) UseDB(string) error { return nil }

func (handler) HandleQuery(string) (*mysql.Result, error) {
	row := make([]byte, 0, len(text)+1)
	row = append(append(row, byte(len(text))), text...)
	return mysql.NewResult(&mysql.Resultset{Fields: []*mysql.Field{field}, RowDatas: []mysql.RowData{row}}), nil
}

func (handler) HandleStmtPrepare(string) (int, int, any, error) {
	h := &stmt.PreparedStmt{Params: 1, RawColumnFields: [][]byte{field.Data}}
	return 1, 1, h, nil
}

func (handler) HandleStmtExecute(_ any, _ string, _ []any) (*mysql.Result, error) {
	row := make([]byte, 0, len(text)+3)
	row = append(append(row, 0, 0, byte(len(text))), text...)
	return mysql.NewResult(&mysql.Resultset{Fields: []*mysql.Field{field}, RowDatas: []mysql.RowData{row}}), nil
}

func serve(address string) error {
	l, err := net.Listen("tcp", address)
	if err != nil {
		return err
	}
	conf := server.NewServer("9.7.4", 255, mysql.AUTH_NATIVE_PASSWORD, nil, nil)
	conf.MaxAllowedPacket = 64 << 20
	for {
		nc, err := l.Accept()
		if err != nil {
			return err
		}
		go handle(conf, nc)
	}
}

func handle(conf *server.Server, nc net.Conn) {
	defer nc.Close()
	auth := server.NewInMemoryAuthenticationHandler()
	if err := auth.AddUser("lean", ""); err != nil {
		return
	}
	c, err := conf.NewCustomizedConn(nc, auth, handler{})
	if err != nil {
		return
	}
	for l := newLean(c); !c.Closed(); {
		if l.handle() != nil {
			return
		}
	}
}

// What follows is internal/server/idle.go without its counters.

type patient struct {
	net.Conn
	early   [512]byte
	at, end int
}

func (p *patient) wait() error {
	for p.at == p.end {
		n, err := p.Conn.Read(p.early[:])
		p.at, p.end = 0, n
		if n == 0 && err != nil {
			return err
		}
	}
	return nil
}

func (p *patient) Read(b []byte) (int, error) {
	if p.at == p.end {
		if len(b) >= len(p.early) {
			return p.Conn.Read(b)
		}
		if err := p.wait(); err != nil {
			return 0, err
		}
	}
	n := copy(b, p.early[p.at:p.end])
	p.at += n
	return n, nil
}

var buffers = sync.Pool{New: func() any {
	c := packet.NewTLSConn(nil)
	c.EnableWriteBuffering(packet.DefaultBufferSize)
	return c
}}

type lean struct {
	conn *server.Conn
	wire *patient
	idle *packet.Conn
}

func newLean(c *server.Conn) *lean {
	l := &lean{conn: c, wire: &patient{Conn: c.Conn.Conn}}
	l.idle = &packet.Conn{Conn: l.wire}
	c.Conn = l.idle
	return l
}

func (l *lean) handle() error {
	if err := l.wire.wait(); err != nil {
		l.conn.Close()
		return err
	}
	b := buffers.Get().(*packet.Conn)
	b.Conn, b.MaxAllowedPacket = l.wire, 64<<20
	l.conn.Conn = b
	if err := l.conn.HandleCommand(); err != nil || l.conn.Conn != b {
		return err
	}
	l.conn.Conn, b.Conn = l.idle, nil
	buffers.Put(b)
	return nil
}
