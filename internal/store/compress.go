package store

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"math/rand/v2"
	"runtime"
	"slices"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/klauspost/compress/flate"
	"github.com/klauspost/compress/zstd"
	"github.com/pierrec/lz4/v4"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A compressed column has its values compressed one by one within the encoded row:
//
//	tagPacked, tag of the value, method, length, compressed length, compressed bytes
//
// So a value tells itself whether and how it is compressed, and one that does not get
// smaller is stored as in other columns. Only the dictionary comes from the column, which is
// why all rows are written anew if that changes.

// Compression is how the values of a column are compressed.
type Compression struct {
	Method     Method `json:"method,omitempty"`
	Dictionary int64  `json:"dictionary,omitempty"` // id, 0 for none

	with *Dictionary
}

// Same reports whether values compressed as a tells can be left alone if b is wanted.
func (a *Compression) Same(b *Compression) bool {
	if a == nil || b == nil {
		return a == b
	}
	return a.Method == b.Method && a.Dictionary == b.Dictionary
}

// With returns the dictionary, or nil.
func (a *Compression) With() *Dictionary { return a.with }

// Method is an algorithm. The numbers are stored.
type Method uint8

const (
	Zlib Method = iota // what other databases have
	LZ4
	Zstd
)

var methodNames = []string{"ZLIB", "LZ4", "ZSTD"}

func (m Method) String() string { return methodNames[m] }

// MethodNamed finds an algorithm by its name.
func MethodNamed(name string) (Method, bool) {
	i := slices.Index(methodNames, strings.ToUpper(name))
	return Method(max(i, 0)), i >= 0
}

// Packing has the settings for values that are being compressed.
type Packing struct {
	Threshold int // longer values are compressed
	Zlib      int // level, 0 for not at all
	Zstd      int
}

// UsualPacking has the defaults.
var UsualPacking = Packing{Threshold: 96, Zlib: 6, Zstd: 3}

// SetPacking changes the settings for this server.
func (d *DB) SetPacking(p Packing) { d.pack.Store(&p) }

func (d *DB) packing() *Packing {
	if p := d.pack.Load(); p != nil {
		return p
	}
	return &UsualPacking
}

func (t *Txn) packing() *Packing {
	if t.Packing != nil {
		return t.Packing
	}
	return t.db.packing()
}

// Dictionary is text that is likely to occur in values, so that these can refer to it. It
// never changes:
//
//	(ks, "m", "d", name in lower case)    Dictionary (JSON)
type Dictionary struct {
	ID   int64  `json:"id"`
	Name string `json:"name"`
	Data []byte `json:"data"`

	mu   sync.Mutex
	used map[int]any // compressors and decompressors, see made
}

// LongestDictionary is how many bytes zlib can use.
const LongestDictionary = 32506

var (
	// ErrDictionaryExists and the others are errors about dictionaries.
	ErrDictionaryExists = errors.New("dictionary exists")
	ErrNoDictionary     = errors.New("no such dictionary")
	ErrDictionaryUsed   = errors.New("dictionary is in use")
)

func (k keyspace) dictionaries() fdb.Key { return k.key("m", "d") }
func (k keyspace) dictionary(name string) fdb.Key {
	return k.key("m", "d", strings.ToLower(name))
}

// Dictionary finds one by its name.
func (c *Catalog) Dictionary(name string) *Dictionary {
	for _, x := range c.Dictionaries {
		if strings.EqualFold(x.Name, name) {
			return x
		}
	}
	return nil
}

func (c *Catalog) dictionary(id int64) *Dictionary {
	for _, x := range c.Dictionaries {
		if x.ID == id {
			return x
		}
	}
	return nil
}

// loadDictionaries fills in c.Dictionaries. Those that before has stay the same, along with
// what was made for them.
func (c *Catalog) loadDictionaries(kvs []fdb.KeyValue, before *Catalog) error {
	for _, kv := range kvs {
		x := &Dictionary{}
		if err := json.Unmarshal(kv.Value, x); err != nil {
			return err
		}
		if before != nil {
			if old := before.dictionary(x.ID); old != nil && old.Name == x.Name && bytes.Equal(old.Data, x.Data) {
				x = old
			}
		}
		c.Dictionaries = append(c.Dictionaries, x)
	}
	for _, s := range c.Schemas {
		for _, t := range s.Tables {
			for _, col := range t.Columns {
				if k := col.Compression; k != nil && k.Dictionary != 0 {
					if k.with = c.dictionary(k.Dictionary); k.with == nil {
						return errors.New("the compression dictionary of " + t.Schema + "." + t.Name + "." + col.Name + " is missing")
					}
				}
			}
		}
	}
	return nil
}

// Use sets the dictionary, which is one of the catalog.
func (a *Compression) Use(x *Dictionary) { a.Dictionary, a.with = x.ID, x }

// CreateDictionary stores a new one.
func (d *DB) CreateDictionary(name string, data []byte) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		if c.Dictionary(name) != nil {
			return ErrDictionaryExists
		}
		id, err := t.allocateIDs(1)
		if err != nil {
			return err
		}
		b, err := json.Marshal(&Dictionary{ID: id, Name: name, Data: data})
		if err == nil {
			t.set(d.ks.dictionary(name), b)
		}
		return err
	})
}

// DropDictionary removes one that no table uses.
func (d *DB) DropDictionary(name string) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		x := c.Dictionary(name)
		if x == nil {
			return ErrNoDictionary
		}
		for _, s := range c.Schemas {
			for _, tab := range s.Tables {
				if tab.Rewrite != nil { // the new definition is not here
					return errTableBusy
				}
				for _, col := range tab.Columns {
					if col.Compression != nil && col.Compression.Dictionary == x.ID {
						return ErrDictionaryUsed
					}
				}
			}
		}
		t.clear(d.ks.dictionary(name))
		return nil
	})
}

// known checks that the dictionaries of a definition are still there.
func (c *Catalog) known(def *Table) error {
	for _, col := range def.Columns {
		if k := col.Compression; k != nil && k.Dictionary != 0 && c.dictionary(k.Dictionary) == nil {
			return ErrNoDictionary
		}
	}
	return nil
}

// PackingStats counts what compressed columns did on this server.
type PackingStats struct {
	Packed, PackedFrom, PackedTo int64 // values, bytes before and after
	Unpacked, UnpackedTo         int64
}

// Many cores count at the same time, so each of them mostly has counters of its own.
var packingCounts [16]struct {
	atomic [5]atomic.Int64
	_      [88]byte
}

func countPacking(first int, n ...int64) {
	c := &packingCounts[rand.Uint32()%uint32(len(packingCounts))]
	for i, x := range n {
		c.atomic[first+i].Add(x)
	}
}

// PackingCounts returns the numbers since the start.
func PackingCounts() (s PackingStats) {
	for i := range packingCounts {
		c := &packingCounts[i].atomic
		s.Packed += c[0].Load()
		s.PackedFrom += c[1].Load()
		s.PackedTo += c[2].Load()
		s.Unpacked += c[3].Load()
		s.UnpackedTo += c[4].Load()
	}
	return s
}

// pack appends the value s, whose tag is given, to b if it gets smaller.
func (a *Compression) pack(b []byte, tag byte, s string, p *Packing) ([]byte, bool) {
	if len(s) <= p.Threshold || a.Method == Zlib && p.Zlib == 0 {
		return b, false
	}
	small, err := a.squeeze(unsafeBytes(s), p)
	const overhead = 6 // the tags and the length more than usual
	if err != nil || len(small) == 0 || len(small)+overhead >= len(s) {
		countPacking(0, 1, int64(len(s)), int64(len(s)))
		return b, false
	}
	countPacking(0, 1, int64(len(s)), int64(len(small)))
	b = append(b, tagPacked, tag, byte(a.Method))
	b = binary.AppendUvarint(b, uint64(len(s)))
	b = binary.AppendUvarint(b, uint64(len(small)))
	return append(b, small...), true
}

func (a *Compression) squeeze(s []byte, p *Packing) ([]byte, error) {
	switch a.Method {
	case Zlib:
		return a.with.deflate(s, p.Zlib)
	case LZ4:
		return a.with.lz4(s)
	}
	x := a.with
	if len(s) > dictionaryWindow {
		x = nil // it says so itself
	}
	enc, err := x.encoder(p.Zstd)
	if err != nil {
		return nil, err
	}
	return enc.EncodeAll(s, nil), nil
}

// unpack returns the value of size bytes that was compressed.
func (x *Dictionary) unpack(m Method, small []byte, size int) (string, error) {
	out := make([]byte, size)
	n, err := 0, error(nil)
	switch m {
	case Zlib:
		err = x.inflate(out, small)
		n = size
	case LZ4:
		if data := x.end(lz4Window); data != nil {
			n, err = lz4.UncompressBlockWithDict(small, out, data)
		} else {
			n, err = lz4.UncompressBlock(small, out)
		}
	case Zstd:
		var dec *zstd.Decoder
		if dec, err = x.decoder(); err == nil {
			var got []byte
			got, err = dec.DecodeAll(small, out[:0])
			if n = len(got); n == size {
				out = got
			}
		}
	default:
		err = errCorruptRow
	}
	if err != nil || n != size {
		return "", errCorruptRow
	}
	countPacking(3, 1, int64(size))
	return unsafeString(out), nil
}

// data returns the text of a dictionary, which can be nil.
func (x *Dictionary) data() []byte {
	if x == nil || len(x.Data) == 0 {
		return nil
	}
	return x.Data
}

// end returns at most the last n bytes of it.
func (x *Dictionary) end(n int) []byte {
	d := x.data()
	return d[max(0, len(d)-n):]
}

// none keeps what values without a dictionary need.
var none = &Dictionary{}

// made returns what was made for a dictionary and a purpose, and makes it the first time.
func (x *Dictionary) made(purpose int, make func() (any, error)) (any, error) {
	if x == nil {
		x = none
	}
	x.mu.Lock()
	defer x.mu.Unlock()
	if v := x.used[purpose]; v != nil {
		return v, nil
	}
	v, err := make()
	if err != nil {
		return nil, err
	}
	if x.used == nil {
		x.used = map[int]any{}
	}
	x.used[purpose] = v
	return v, nil
}

// Purposes of made: a level of zlib, or these.
const (
	forInflating = 100
	forLZ4       = 101
	forDecoding  = 102
	forEncoding  = 200 // and the level of zstd
)

func (x *Dictionary) deflate(s []byte, level int) ([]byte, error) {
	v, err := x.made(level, func() (any, error) { return &sync.Pool{}, nil })
	if err != nil {
		return nil, err
	}
	pool := v.(*sync.Pool)
	var out bytes.Buffer
	out.Grow(len(s)/2 + 64)
	w, _ := pool.Get().(*flate.Writer)
	if w == nil {
		if w, err = flate.NewWriterDict(&out, level, x.data()); err != nil {
			return nil, err
		}
	} else {
		w.Reset(&out)
	}
	if _, err := w.Write(s); err != nil {
		return nil, err
	}
	if err := w.Close(); err != nil {
		return nil, err
	}
	pool.Put(w)
	return out.Bytes(), nil
}

func (x *Dictionary) inflate(out, small []byte) error {
	v, err := x.made(forInflating, func() (any, error) { return &sync.Pool{}, nil })
	if err != nil {
		return err
	}
	pool := v.(*sync.Pool)
	in := bytes.NewReader(small)
	r, _ := pool.Get().(io.ReadCloser)
	if r == nil {
		r = flate.NewReaderDict(in, x.data())
	} else if err := r.(flate.Resetter).Reset(in, x.data()); err != nil {
		return err
	}
	if _, err := io.ReadFull(r, out); err != nil {
		return err
	}
	pool.Put(r)
	return nil
}

// dictionaryWindow is the size of the largest values that zstd compresses with a dictionary.
// Each core needs as much memory for that. Text of a few KB makes no difference to larger ones.
const dictionaryWindow = 8 * (LongestDictionary + 262)

// trained is how dictionaries begin that the program zstd has made from samples. They have
// more than text in them.
var trained = []byte{0x37, 0xa4, 0x30, 0xec}

// encoder returns the compressor of zstd. The highest levels need tens of MB for each core,
// so that few of them work at the same time.
func (x *Dictionary) encoder(level int) (*zstd.Encoder, error) {
	speed := zstd.EncoderLevelFromZstd(level)
	v, err := x.made(forEncoding+int(speed), func() (any, error) {
		atOnce := runtime.GOMAXPROCS(0)
		if speed >= zstd.SpeedBestCompression {
			atOnce = min(atOnce, 2)
		}
		options := []zstd.EOption{zstd.WithEncoderLevel(speed), zstd.WithEncoderCRC(false), zstd.WithSingleSegment(true),
			zstd.WithEncoderConcurrency(atOnce), zstd.WithLowerEncoderMem(true)}
		if d := x.data(); bytes.HasPrefix(d, trained) {
			options = append(options, zstd.WithEncoderDict(d), zstd.WithWindowSize(dictionaryWindow))
		} else if d != nil {
			options = append(options, zstd.WithEncoderDictRaw(1, d), zstd.WithWindowSize(dictionaryWindow))
		}
		return zstd.NewWriter(nil, options...)
	})
	if err != nil {
		return nil, err
	}
	return v.(*zstd.Encoder), nil
}

func (x *Dictionary) decoder() (*zstd.Decoder, error) {
	v, err := x.made(forDecoding, func() (any, error) {
		options := []zstd.DOption{zstd.WithDecoderConcurrency(0), zstd.WithDecoderLowmem(true)}
		if d := x.data(); bytes.HasPrefix(d, trained) {
			options = append(options, zstd.WithDecoderDicts(d))
		} else if d != nil {
			options = append(options, zstd.WithDecoderDictRaw(1, d))
		}
		return zstd.NewReader(nil, options...)
	})
	if err != nil {
		return nil, err
	}
	return v.(*zstd.Decoder), nil
}

// Usable tells why the data cannot serve as a dictionary for zstd, which has a format of its
// own for trained ones.
func (x *Dictionary) Usable() error {
	_, err := x.encoder(UsualPacking.Zstd)
	if err == nil {
		_, err = x.decoder()
	}
	return err
}

func (x *Dictionary) lz4(s []byte) ([]byte, error) {
	out := make([]byte, len(s)) // if it does not fit, it is not worth it
	d := x.end(lz4Window)
	if d == nil {
		v, err := x.made(forLZ4, func() (any, error) { return &sync.Pool{New: func() any { return new(lz4.Compressor) }}, nil })
		if err != nil {
			return nil, err
		}
		pool := v.(*sync.Pool)
		c := pool.Get().(*lz4.Compressor)
		n, err := c.CompressBlock(s, out)
		pool.Put(c)
		if errors.Is(err, lz4.ErrInvalidSourceShortBuffer) {
			return nil, nil
		}
		return out[:n], err
	}
	v, err := x.made(forLZ4, func() (any, error) { return newLZ4Dictionary(d), nil })
	if err != nil {
		return nil, err
	}
	return v.(*lz4Dictionary).compress(s, out[:0]), nil
}
