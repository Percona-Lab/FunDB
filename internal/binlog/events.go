// Package binlog turns what FunDB has logged into the binary log that MySQL
// replicas expect: files with events at certain positions, although there are no
// files.
package binlog

import (
	"encoding/binary"
	"fmt"
	"hash/crc32"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/google/uuid"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Numbers of events in MySQL's binary log.
const (
	queryEvent     = 2
	rotateEvent    = 4
	formatEvent    = 15
	xidEvent       = 16
	heartbeatEvent = 27
	gtidEvent      = 33
	previousEvent  = 35

	headerSize   = 19
	checksumSize = 4
	artificial   = 0x20 // flag of an event that is not in the file

	// Another file begins when one has so many bytes or is so old in microseconds.
	FileSize = 256 << 20
	fileAge  = 3600e6
	// firstPos follows the four bytes with which files begin.
	firstPos = 4

	version = 80400 // of the format, that of MySQL 8.4
)

// headerLengths are the sizes of the fixed parts of all events, by their number.
var headerLengths = []byte{0, 13, 0, 8, 0, 0, 0, 0, 4, 0, 4, 0, 0, 0, 99, 0, 4, 26, 8, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 10, 10, 10, 42, 42, 0, 18, 52, 0, 10, 40, 0, 0}

// FileName returns the name of the n-th file.
func FileName(n int) string { return fmt.Sprintf("binlog.%06d", n) }

// FileNumber reverses FileName.
func FileNumber(name string) (int, bool) {
	digits, ok := strings.CutPrefix(name, "binlog.")
	n, err := strconv.Atoi(digits)
	return n, ok && err == nil && n > 0
}

// QueryBody returns the body of a QUERY event for a statement in schema.
// collation is the number of the connection's collation.
func QueryBody(schema, text string, modes uint64, collation int, foreignKeyChecks bool, micros int, zone string) []byte {
	options := uint32(0)
	if !foreignKeyChecks {
		options |= 1 << 26
	}
	vars := binary.LittleEndian.AppendUint32([]byte{0}, options)
	vars = binary.LittleEndian.AppendUint64(append(vars, 1), modes)
	vars = append(vars, 6, 3, 's', 't', 'd')
	vars = append(vars, 4, 255, 0, byte(collation), byte(collation>>8), 255, 0) // 255: utf8mb4_0900_ai_ci
	vars = append(append(vars, 5, byte(len(zone))), zone...)
	vars = append(vars, 13, byte(micros), byte(micros>>8), byte(micros>>16)) // of the statement's time
	vars = append(vars, 16, 1)                                               // explicit_defaults_for_timestamp
	vars = append(vars, 18, 255, 0)                                          // default_collation_for_utf8mb4
	b := append(make([]byte, 8), byte(len(schema)), 0, 0)
	b = binary.LittleEndian.AppendUint16(b, uint16(len(vars)))
	b = append(append(append(b, vars...), schema...), 0)
	return append(b, text...)
}

var beginBody = QueryBody("", "BEGIN", 0, 255, true, 0, "+00:00")

// transaction describes an item of the log on its way to a replica.
type transaction struct {
	item     *store.LogItem
	source   [16]byte
	number   int64
	xid      int64
	server   uint32
	original int64 // time in microseconds
}

func (x *transaction) gtidSize() (size int, length uint64) {
	size = headerSize + 42 + 7 + 4 + checksumSize
	if x.original != x.item.Time {
		size += 7
	}
	rest := uint64(size)
	for _, e := range x.item.Events {
		rest += uint64(headerSize + len(e.Body) + checksumSize)
	}
	if y := x.item.Body; y != nil {
		rest += uint64(y.Bytes + y.Count*(headerSize+checksumSize))
	}
	if !x.item.Statement {
		rest += uint64(headerSize + len(beginBody) + checksumSize + headerSize + 8 + checksumSize)
	}
	for _, n := range []uint64{1, 3, 4, 9} {
		if len(store.AppendLength(nil, rest+n)) == int(n) {
			return size + int(n), rest + n
		}
	}
	return size, rest
}

// size returns how many bytes of the file the transaction takes.
func (x *transaction) size() uint64 {
	_, n := x.gtidSize()
	return n
}

// gtid returns the body of the event with the transaction's identifier.
// Replicas may apply it at the same time as those after number last.
func (x *transaction) gtid(last, sequence int64) []byte {
	flags := byte(0) // only changes of rows
	if x.item.Statement {
		flags = 1
	}
	b := append([]byte{flags}, x.source[:]...)
	b = binary.LittleEndian.AppendUint64(b, uint64(x.number))
	b = append(b, 2)
	b = binary.LittleEndian.AppendUint64(b, uint64(last))
	b = binary.LittleEndian.AppendUint64(b, uint64(sequence))
	seven := func(n uint64) {
		b = append(b, byte(n), byte(n>>8), byte(n>>16), byte(n>>24), byte(n>>32), byte(n>>40), byte(n>>48))
	}
	if x.original != x.item.Time {
		seven(uint64(x.item.Time) | 1<<55)
		seven(uint64(x.original))
	} else {
		seven(uint64(x.item.Time))
	}
	_, length := x.gtidSize()
	b = store.AppendLength(b, length)
	return binary.LittleEndian.AppendUint32(b, version)
}

func formatBody(serverVersion string) []byte {
	b := make([]byte, 2+50+4+1)
	b[0] = 4
	copy(b[2:51], serverVersion)
	b[56] = headerSize
	b = append(b, headerLengths...)
	return append(b, 1) // checksums are CRC32
}

func rotateBody(file int, pos uint64) []byte {
	return append(binary.LittleEndian.AppendUint64(nil, pos), FileName(file)...)
}

// frame returns an event with its header and checksum. pos is where it ends.
func frame(b []byte, typ byte, body []byte, server, stamp uint32, pos uint32, flags uint16, checksum bool) []byte {
	start := len(b)
	size := headerSize + len(body)
	if checksum {
		size += checksumSize
	}
	b = binary.LittleEndian.AppendUint32(b, stamp)
	b = append(b, typ)
	b = binary.LittleEndian.AppendUint32(b, server)
	b = binary.LittleEndian.AppendUint32(b, uint32(size))
	b = binary.LittleEndian.AppendUint32(b, pos)
	b = binary.LittleEndian.AppendUint16(b, flags)
	b = append(b, body...)
	if checksum {
		b = binary.LittleEndian.AppendUint32(b, crc32.ChecksumIEEE(b[start:]))
	}
	return b
}

// State is how far the log has been read, and what is known there.
type State struct {
	store.LogMark
	own    uuid.UUID
	others *mysql.MysqlGTIDSet
}

func newState(m *store.LogMark, own uuid.UUID) (*State, error) {
	set, err := mysql.ParseMysqlGTIDSet(m.Others)
	if err != nil {
		return nil, err
	}
	return &State{LogMark: *m, own: own, others: set.(*mysql.MysqlGTIDSet)}, nil
}

// Executed returns the GTIDs of all transactions up to here.
func (s *State) Executed() *mysql.MysqlGTIDSet {
	set := s.others.Clone().(*mysql.MysqlGTIDSet)
	if s.Number > 0 {
		(*set)[s.own] = map[mysql.Tag]mysql.IntervalSlice{{}: {{Start: 1, Stop: s.Number + 1}}}
	}
	return set
}

// mark returns what others need to go on from here.
func (s *State) mark() store.LogMark {
	m := s.LogMark
	m.Others = s.others.String()
	return m
}

func (s *State) previousBody() []byte { return s.Executed().Encode() }

// headSize is what the beginning of a file takes.
func (s *State) headSize() uint32 {
	return uint32(firstPos + headerSize + len(formatBody("")) + checksumSize + headerSize + len(s.previousBody()) + checksumSize)
}

// next gives the item its identity and moves on behind it.
func (s *State) next(item *store.LogItem, server uint32) transaction {
	x := transaction{item: item, source: s.own, server: server, original: item.Time}
	if o := item.Origin; o != nil {
		x.source, x.number, x.server, x.original = o.Source, o.Number, o.Server, o.Time
		s.others.AddGTID(uuid.UUID(o.Source), o.Number)
	} else {
		if item.Server != 0 {
			x.server = item.Server
		}
		s.Number++
		x.number = s.Number
	}
	x.xid = s.Number
	s.Pos += uint32(x.size())
	s.Time, s.Before = item.Time, 0
	if s.Began == 0 {
		s.Began = item.Time
	}
	return x
}

// full reports whether the next transaction belongs in another file.
func (s *State) full() bool { return s.Pos >= FileSize || s.Time-s.Began > fileAge }

const rotateSize = headerSize + 8 + 13 + checksumSize // while names have six digits

// rotate moves on to the next file.
func (s *State) rotate() {
	s.Before = s.Pos + rotateSize
	s.File++
	s.Began = 0
	s.Pos = s.headSize()
}
