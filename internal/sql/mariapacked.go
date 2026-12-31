package sql

import (
	"bytes"
	"compress/flate"
	"compress/zlib"
	"errors"
	"io"
	"math"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/replication"
)

// The binary log of MariaDB has the values of its compressed columns as they are stored. The
// library does not know the types of these columns, so events are read here: they get the
// types that the values have when they are not compressed.
//
// A value begins with a byte. 0 means that the rest is as it is. Otherwise the upper half is
// the method, for which there is only zlib, 8 means that there is no header of zlib, and the
// rest is how many bytes the length has that follows, the highest first.

const (
	mariaBlobPacked = 140
	mariaTextPacked = 141
	mariaZlib       = 8
)

// mariaEvents reads the events of a MariaDB server.
type mariaEvents struct {
	parser *replication.BinlogParser
	packed map[uint64][]int // compressed columns of the tables, by their numbers in the log
}

func newMariaEvents() *mariaEvents {
	p := replication.NewBinlogParser()
	p.SetFlavor(mysql.MariaDBFlavor)
	p.SetTimestampStringLocation(time.UTC)
	p.SetRenderJSONAsMySQLText(true)
	p.SetVerifyChecksum(false) // that was done
	return &mariaEvents{p, map[uint64][]int{}}
}

var errPackedValue = errors.New("a value of a compressed column cannot be read")

// read returns the event that arrived as bytes.
func (m *mariaEvents) read(e *replication.BinlogEvent) (*replication.BinlogEvent, error) {
	raw := e.RawData
	var packed []int
	isMap := e.Header.EventType == replication.TABLE_MAP_EVENT
	if isMap {
		packed = plainTypes(raw)
	}
	out, err := m.parser.Parse(raw)
	if err != nil {
		return nil, err
	}
	out.Header = e.Header // with the position
	switch x := out.Event.(type) {
	case *replication.TableMapEvent:
		if delete(m.packed, x.TableID); len(packed) > 0 {
			m.packed[x.TableID] = packed
		}
	case *replication.RowsEvent:
		for _, i := range m.packed[x.TableID] {
			for _, row := range x.Rows {
				if i >= len(row) {
					return nil, errPackedValue
				}
				if row[i], err = unpackMaria(row[i]); err != nil {
					return nil, err
				}
			}
		}
	}
	return out, nil
}

// plainTypes changes the types of compressed columns in the event that describes a table,
// and returns which these are.
func plainTypes(raw []byte) (packed []int) {
	at := replication.EventHeaderSize + 8 // the number of the table and flags
	for range 2 {                         // the names of schema and table
		if at >= len(raw) {
			return nil
		}
		at += int(raw[at]) + 2
	}
	if at >= len(raw) {
		return nil
	}
	count, isNull, n := mysql.LengthEncodedInt(raw[at:])
	if at += n; isNull || count > uint64(len(raw)-at) {
		return nil
	}
	for i, t := range raw[at : at+int(count)] {
		switch t {
		case mariaBlobPacked:
			raw[at+i] = mysql.MYSQL_TYPE_BLOB
		case mariaTextPacked:
			raw[at+i] = mysql.MYSQL_TYPE_VARCHAR
		default:
			continue
		}
		packed = append(packed, i)
	}
	return packed
}

// unpackMaria returns a value without compression, as text or bytes like it was.
func unpackMaria(v any) (any, error) {
	switch v := v.(type) {
	case string:
		b, err := inflateMaria([]byte(v))
		return string(b), err
	case []byte:
		return inflateMaria(v)
	}
	return v, nil
}

func inflateMaria(b []byte) ([]byte, error) {
	if len(b) == 0 {
		return b, nil
	}
	if b[0] == 0 {
		return b[1:], nil
	}
	digits, bare := int(b[0]&7), b[0]&8 != 0
	if b[0]>>4 != mariaZlib || len(b) < 1+digits {
		return nil, errPackedValue
	}
	size := uint64(0)
	for _, d := range b[1 : 1+digits] {
		size = size<<8 | uint64(d)
	}
	b = b[1+digits:]
	// what deflate can save is limited
	if size > math.MaxUint32 || size > (uint64(len(b))+16)*1040 {
		return nil, errPackedValue
	}
	var in io.Reader
	var err error
	if bare {
		in = flate.NewReader(bytes.NewReader(b))
	} else if in, err = zlib.NewReader(bytes.NewReader(b)); err != nil {
		return nil, errPackedValue
	}
	out := make([]byte, size)
	if _, err := io.ReadFull(in, out); err != nil {
		return nil, errPackedValue
	}
	return out, nil
}
