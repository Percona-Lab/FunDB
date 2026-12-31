package export

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"hash/crc32"
	"io"
	"math"
	"math/bits"
	"runtime"
	"sync"
	"unicode/utf8"

	"github.com/klauspost/compress/s2"
	"github.com/klauspost/compress/zstd"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file writes Apache Parquet: row groups, one after another, in which each column has
// a chunk of pages, and at the end what is where. Columns are optional, as also those
// without NULL can have dates that no other system knows. Values that repeat are
// put into a dictionary, others are written as they are.
//
// The next row group fills while the one before is compressed and written, so there are at
// most two in memory.

const (
	magic = "PAR1"
	// groupRows and groupBytes limit a row group, whichever comes first, unless there is
	// less memory. Readers work on row groups at the same time and skip some of them.
	groupRows  = 1 << 20
	groupBytes = 128 << 20
	pageBytes  = 1 << 20
	pageRows   = 1 << 17
	// longestBound is up to which length texts are kept as the smallest or largest one.
	longestBound = 64
	// Dictionaries end when they get larger than this.
	dictionaryBytes  = 1 << 20
	dictionaryValues = 1 << 16
)

// The physical types of Parquet.
const (
	physicalInt32   = 1
	physicalInt64   = 2
	physicalFloat   = 4
	physicalDouble  = 5
	physicalBytes   = 6
	physicalFixed   = 7
	encodingPlain   = 0
	encodingRLE     = 3
	encodingIndexes = 8 // of a dictionary
)

type parquetWriter struct {
	to      io.Writer
	at      int64
	columns []Column
	lost    *int64
	codec   int
	level   int
	zstd    *zstd.Encoder
	limit   int64 // bytes of a row group
	rows    int
	chunks  []*chunk
	spare   chan []*chunk // of the group that has been written
	groups  []rowGroup
	total   int64
	writing sync.WaitGroup
	err     error // of the writing goroutine; to be read after waiting
	sent    int64 // the same as at, for size
	mu      sync.Mutex
	places  places
}

type rowGroup struct {
	rows   int
	raw    int64 // bytes before compression
	size   int64
	at     int64
	chunks []chunkInfo
}

type chunkInfo struct {
	encodings        []int
	raw, size        int64
	data, dictionary int64 // offsets; dictionary is 0 if there is none
	nulls            int64
	low, high        []byte
	bounded          bool
}

func newParquet(to io.Writer, columns []Column, o Options, lost *int64) (*parquetWriter, error) {
	w := &parquetWriter{to: to, columns: columns, lost: lost, level: o.Level, limit: groupBytes, spare: make(chan []*chunk, 1)}
	if o.Memory > 0 {
		w.limit = min(w.limit, max(o.Memory, 1<<20))
	}
	if o.MaxSize > 0 {
		w.limit = min(w.limit, max(o.MaxSize, 1<<20))
	}
	switch o.Compression {
	case None:
	case Snappy:
		w.codec = 1
	case Gzip:
		if w.codec = 2; w.level == 0 {
			w.level = -1
		}
	case Zstd, "":
		w.codec = 6
		z, err := newZstd(o.Level)
		if err != nil {
			return nil, err
		}
		w.zstd = z
	}
	w.chunks = w.newChunks()
	w.spare <- w.newChunks()
	return w, w.send([]byte(magic))
}

func (w *parquetWriter) newChunks() []*chunk {
	list := make([]*chunk, len(w.columns))
	for i := range list {
		list[i] = newChunk(&w.columns[i])
	}
	return list
}

func (w *parquetWriter) send(b []byte) error {
	n, err := w.to.Write(b)
	w.at += int64(n)
	w.mu.Lock()
	w.sent = w.at
	w.mu.Unlock()
	return err
}

func (w *parquetWriter) write(vals []store.Value) error {
	var held int64
	for i, v := range vals {
		if w.columns[i].Geometry && !v.IsNull() {
			srid, wkb := wkbOf(v)
			w.places.add(i, srid)
			v = store.BytesValue(wkb)
		}
		lost, err := w.chunks[i].add(v)
		if err != nil {
			return err
		}
		if lost {
			*w.lost++
		}
		held += w.chunks[i].held
	}
	if w.rows++; w.rows >= groupRows || held >= w.limit {
		return w.flush()
	}
	return nil
}

func (w *parquetWriter) size() int64 {
	w.mu.Lock()
	defer w.mu.Unlock()
	return w.sent
}

// flush hands a row group over to be written, once the one before is.
func (w *parquetWriter) flush() error {
	w.writing.Wait()
	if w.err != nil {
		return w.err
	}
	next := <-w.spare
	full, rows := w.chunks, w.rows
	w.chunks, w.rows = next, 0
	w.total += int64(rows)
	w.writing.Go(func() {
		w.err = w.group(full, rows)
		w.spare <- full
	})
	return nil
}

// group writes a row group. The columns are compressed at the same time.
func (w *parquetWriter) group(chunks []*chunk, rows int) error {
	g := rowGroup{rows: rows, at: w.at}
	type result struct {
		pages []byte
		info  chunkInfo
		err   error
	}
	results := make([]chan result, len(chunks))
	slots := make(chan struct{}, runtime.GOMAXPROCS(0))
	stop := make(chan struct{})
	defer close(stop)
	for i := range chunks {
		results[i] = make(chan result, 1)
	}
	go func() {
		for i, c := range chunks {
			select {
			case slots <- struct{}{}:
			case <-stop:
				return
			}
			go func() {
				defer func() { <-slots }()
				var r result
				r.pages, r.info, r.err = c.encode(w)
				results[i] <- r
			}()
		}
	}()
	var failed error
	for i := range chunks {
		r := <-results[i]
		if failed != nil { // the others are still at work on what will be used again
			continue
		}
		if failed = r.err; failed != nil {
			continue
		}
		r.info.data += w.at
		if r.info.dictionary >= 0 {
			r.info.dictionary += w.at
		}
		g.raw, g.size = g.raw+r.info.raw, g.size+r.info.size
		g.chunks = append(g.chunks, r.info)
		failed = w.send(r.pages)
		chunks[i].reset()
	}
	w.groups = append(w.groups, g)
	return failed
}

func (w *parquetWriter) finish() error {
	if w.rows > 0 {
		if err := w.flush(); err != nil {
			return err
		}
	}
	w.stop()
	if w.err != nil {
		return w.err
	}
	footer := w.footer()
	footer = binary.LittleEndian.AppendUint32(footer, uint32(len(footer)))
	return w.send(append(footer, magic...))
}

func (w *parquetWriter) stop() {
	w.writing.Wait()
	if w.zstd != nil {
		w.zstd.Close()
		w.zstd = nil
	}
}

// pack compresses the content of a page.
func (w *parquetWriter) pack(b []byte) []byte {
	switch w.codec {
	case 1:
		return s2.EncodeSnappy(nil, b)
	case 2:
		return zip(b, w.level, nil)
	case 6:
		return w.zstd.EncodeAll(b, nil)
	}
	return b
}

// places has the SRIDs that were found in the geometries of each column.
type places map[int]map[uint32]bool

func (p *places) add(column int, srid uint32) {
	if *p == nil {
		*p = places{}
	}
	if (*p)[column] == nil {
		(*p)[column] = map[uint32]bool{}
	}
	if len((*p)[column]) < 2 {
		(*p)[column][srid] = true
	}
}

// describe returns the metadata of the GeoParquet format, which programs for maps read, or ""
// without geometries. It names the spatial reference system only for longitudes and latitudes
// in WGS 84, which is what the format takes for granted; any other is unknown there.
func (p places) describe(columns []Column) string {
	first, list := "", map[string]any{}
	for i, c := range columns {
		if !c.Geometry {
			continue
		}
		if first == "" {
			first = c.Name
		}
		about := map[string]any{"encoding": "WKB", "geometry_types": []string{}, "crs": nil}
		if len(p[i]) == 1 {
			for srid := range p[i] {
				if about["srid"] = srid; srid == 4326 {
					delete(about, "crs")
				}
			}
		}
		list[c.Name] = about
	}
	if first == "" {
		return ""
	}
	b, _ := json.Marshal(map[string]any{"version": "1.1.0", "primary_column": first, "columns": list})
	return string(b)
}

func (w *parquetWriter) footer() []byte {
	t := &thrift{}
	t.begin(0)
	t.i32(1, 2)
	t.list(2, len(w.columns)+1, thriftStruct)
	t.begin(0)
	t.text(4, "schema")
	t.i32(5, int64(len(w.columns)))
	t.end()
	for i := range w.columns {
		w.columns[i].describe(t)
	}
	t.i64(3, w.total)
	t.list(4, len(w.groups), thriftStruct)
	for i, g := range w.groups {
		t.begin(0)
		t.list(1, len(g.chunks), thriftStruct)
		for j := range g.chunks {
			w.chunkInfo(t, j, &g)
		}
		t.i64(2, g.raw)
		t.i64(3, int64(g.rows))
		t.i64(5, g.at)
		t.i64(6, g.size)
		if i <= math.MaxInt16 {
			t.i16(7, int64(i))
		}
		t.end()
	}
	if text := w.places.describe(w.columns); text != "" {
		t.list(5, 1, thriftStruct)
		t.begin(0)
		t.text(1, "geo")
		t.text(2, text)
		t.end()
	}
	t.text(6, "FunDB")
	t.list(7, len(w.columns), thriftStruct)
	for range w.columns { // the order of the type applies to the bounds
		t.begin(0)
		t.begin(1)
		t.end()
		t.end()
	}
	t.end()
	return t.b
}

func (w *parquetWriter) chunkInfo(t *thrift, j int, g *rowGroup) {
	c, x := &w.columns[j], &g.chunks[j]
	kind, _ := c.physical()
	t.begin(0)
	t.i64(2, 0)
	t.begin(3)
	t.i32(1, int64(kind))
	t.list(2, len(x.encodings), thriftI32)
	for _, e := range x.encodings {
		t.b = binary.AppendVarint(t.b, int64(e))
	}
	t.list(3, 1, thriftBinary)
	t.string(c.Name)
	t.i32(4, int64(w.codec))
	t.i64(5, int64(g.rows))
	t.i64(6, x.raw)
	t.i64(7, x.size)
	t.i64(9, x.data)
	if x.dictionary >= 0 {
		t.i64(11, x.dictionary)
	}
	t.begin(12)
	t.i64(3, x.nulls)
	if x.bounded {
		t.text(5, string(x.high))
		t.text(6, string(x.low))
		t.bool(7, true)
		t.bool(8, true)
	}
	t.end()
	t.end()
	t.end()
}

// physical returns how values are stored, and their size if it is fixed.
func (c *Column) physical() (kind, size int) {
	switch c.Type {
	case Int8, Int16, Int32, Date:
		return physicalInt32, 4
	case Int64, Datetime, Timestamp, Time:
		return physicalInt64, 8
	case Float:
		return physicalFloat, 4
	case Double:
		return physicalDouble, 8
	case Decimal:
		switch {
		case c.Precision <= 9:
			return physicalInt32, 4
		case c.Precision <= 18:
			return physicalInt64, 8
		}
		return physicalFixed, fixedBytes(c.Precision)
	}
	return physicalBytes, 0
}

// describe writes the column's place in the schema: the logical type and, for older
// readers, the one that was used before, if it means the same.
func (c *Column) describe(t *thrift) {
	kind, size := c.physical()
	t.begin(0)
	t.i32(1, int64(kind))
	if kind == physicalFixed {
		t.i32(2, int64(size))
	}
	t.i32(3, 1) // optional
	t.text(4, c.Name)
	logical := func(old, id int, more func()) {
		if old >= 0 {
			t.i32(6, int64(old))
		}
		if c.Type == Decimal {
			t.i32(7, int64(c.Scale))
			t.i32(8, int64(c.Precision))
		}
		t.begin(10)
		t.begin(id)
		if more != nil {
			more()
		}
		t.end()
		t.end()
	}
	micros := func(utc bool) func() {
		return func() {
			t.bool(1, utc)
			t.begin(2)
			t.begin(2)
			t.end()
			t.end()
		}
	}
	switch c.Type {
	case String:
		logical(0, 1, nil)
	case JSON:
		logical(19, 12, nil)
	case Int8, Int16, Int32, Int64:
		n := int(c.Type - Int8)
		old := 15 + n
		if c.Unsigned {
			old = 11 + n
		}
		logical(old, 10, func() {
			t.i8(1, 8<<n)
			t.bool(2, !c.Unsigned)
		})
	case Decimal:
		logical(5, 5, func() {
			t.i32(1, int64(c.Scale))
			t.i32(2, int64(c.Precision))
		})
	case Date:
		logical(6, 6, nil)
	case Time:
		logical(-1, 7, micros(false))
	case Datetime:
		logical(-1, 8, micros(false))
	case Timestamp:
		logical(10, 8, micros(true))
	}
	t.end()
}

// chunk collects the values of a column for a row group.
type chunk struct {
	column     *Column
	kind, unit int // see physical
	present    []byte
	nulls      int64
	held       int64 // bytes of memory

	// Values are numbers or, one after another, bytes with their ends. With a dictionary
	// these are its entries, and indexes has the values.
	numbers []uint64
	data    []byte
	ends    []int
	indexes []uint32
	plain   bool // there is no dictionary
	byText  map[string]uint32
	byValue map[uint64]uint32

	low, high         uint64
	lowText, highText []byte
	some, unbounded   bool
}

func newChunk(c *Column) *chunk {
	k := &chunk{column: c}
	k.kind, k.unit = c.physical()
	k.reset()
	return k
}

func (k *chunk) reset() {
	k.present, k.nulls, k.held = k.present[:0], 0, 0
	k.numbers, k.data, k.ends, k.indexes = k.numbers[:0], k.data[:0], k.ends[:0], k.indexes[:0]
	k.plain, k.some, k.unbounded = false, false, false
	if k.bytes() {
		k.byText = map[string]uint32{}
	} else {
		k.byValue = map[uint64]uint32{}
	}
}

func (k *chunk) bytes() bool { return k.kind == physicalBytes || k.kind == physicalFixed }

func (k *chunk) add(v store.Value) (lost bool, err error) {
	c := k.column
	if v.IsNull() {
		k.null()
		return false, nil
	}
	var n uint64
	switch c.Type {
	case Int8, Int16, Int32, Int64:
		n, err = integerOf(c, v)
	case Float, Double:
		n = floatBits(c, v)
	case Decimal:
		small, large, e := decimalOf(c, v)
		if e != nil {
			return false, e
		}
		if k.kind == physicalFixed {
			var room [32]byte
			k.addBytes(appendFixed(room[:0], small, large, k.unit))
			return false, nil
		}
		n = uint64(small)
	case Date, Datetime, Timestamp, Time:
		var i int64
		switch c.Type {
		case Date:
			i, lost = daysOf(v)
		case Time:
			i, lost = clockOf(v)
		default:
			i, lost = microsOf(v)
		}
		if lost {
			k.null()
			return true, nil
		}
		n = uint64(i)
	default:
		s := v.String()
		if len(s) > math.MaxInt32/2 {
			return false, errTooLarge
		}
		k.addText(s)
		return false, nil
	}
	if err == nil {
		k.addNumber(n)
	}
	return false, err
}

func (k *chunk) null() {
	k.present = append(k.present, 0)
	k.nulls++
	k.held++
}

func (k *chunk) addNumber(n uint64) {
	k.present = append(k.present, 1)
	if !k.some || k.less(n, k.low) {
		k.low = n
	}
	if !k.some || k.less(k.high, n) {
		k.high = n
	}
	k.some = true
	if k.plain {
		k.numbers, k.held = append(k.numbers, n), k.held+9
		return
	}
	i, found := k.byValue[n]
	if !found {
		i = uint32(len(k.numbers))
		k.byValue[n], k.numbers = i, append(k.numbers, n)
		k.held += 32
	}
	k.indexes, k.held = append(k.indexes, i), k.held+5
	if !found && k.varied(len(k.numbers), 8*len(k.numbers)) {
		all := make([]uint64, len(k.indexes), max(2*len(k.indexes), 1024))
		for j, x := range k.indexes {
			all[j] = k.numbers[x]
		}
		k.numbers, k.indexes, k.byValue, k.plain = all, k.indexes[:0], nil, true
		k.held = int64(9 * len(k.present))
	}
}

// varied tells that a dictionary is of no use.
func (k *chunk) varied(values, size int) bool {
	return size > dictionaryBytes || values >= dictionaryValues || len(k.indexes) >= 1024 && values > len(k.indexes)/2
}

func (k *chunk) less(a, b uint64) bool {
	switch {
	case k.kind == physicalFloat:
		return math.Float32frombits(uint32(a)) < math.Float32frombits(uint32(b))
	case k.kind == physicalDouble:
		return math.Float64frombits(a) < math.Float64frombits(b)
	case k.column.Unsigned:
		return a < b
	}
	return int64(a) < int64(b)
}

func (k *chunk) addText(s string) { addBytesTo(k, s) }

func (k *chunk) addBytes(b []byte) { addBytesTo(k, string(b)) }

func addBytesTo(k *chunk, s string) {
	k.present = append(k.present, 1)
	k.bound(s)
	put := func(s string) {
		k.data = append(k.data, s...)
		k.ends = append(k.ends, len(k.data))
	}
	if k.plain {
		put(s)
		k.held += int64(len(s)) + 9
		return
	}
	i, found := k.byText[s]
	if !found {
		i = uint32(len(k.ends))
		k.byText[string(append([]byte{}, s...))] = i // s may be part of something larger
		put(s)
		k.held += int64(2*len(s)) + 48
	}
	k.indexes, k.held = append(k.indexes, i), k.held+5
	if !found && k.varied(len(k.ends), len(k.data)) {
		old, ends := k.data, k.ends
		k.data, k.ends = make([]byte, 0, 2*len(old)), make([]int, 0, 2*len(k.indexes))
		for _, x := range k.indexes {
			put(string(old[start(ends, int(x)):ends[x]]))
		}
		k.indexes, k.byText, k.plain = k.indexes[:0], nil, true
		k.held = int64(len(k.data) + 9*len(k.present))
	}
}

func start(ends []int, i int) int {
	if i == 0 {
		return 0
	}
	return ends[i-1]
}

// bound keeps the smallest and the largest text.
func (k *chunk) bound(s string) {
	if k.unbounded {
		return
	}
	if len(s) > longestBound {
		k.unbounded = true
		return
	}
	cmp := func(b []byte) int {
		if k.kind == physicalFixed && len(s) > 0 && (s[0]^b[0])&0x80 != 0 { // the signs differ
			return int(b[0]>>7) - int(s[0]>>7)
		}
		return bytes.Compare([]byte(s), b)
	}
	if !k.some || cmp(k.lowText) < 0 {
		k.lowText = append(k.lowText[:0], s...)
	}
	if !k.some || cmp(k.highText) > 0 {
		k.highText = append(k.highText[:0], s...)
	}
	k.some = true
}

// encode returns the pages. Offsets in info count from the first of them.
func (k *chunk) encode(w *parquetWriter) (out []byte, info chunkInfo, err error) {
	info = chunkInfo{nulls: k.nulls, dictionary: -1, encodings: []int{encodingPlain, encodingRLE}}
	page := func(t *thrift, content []byte, more func(*thrift)) error {
		packed := w.pack(content)
		if len(content) > math.MaxInt32 || len(packed) > math.MaxInt32 {
			return errTooLarge
		}
		t.i32(2, int64(len(content)))
		t.i32(3, int64(len(packed)))
		t.i32(4, int64(int32(crc32.ChecksumIEEE(packed))))
		more(t)
		t.end()
		out = append(append(out, t.b...), packed...)
		info.raw += int64(len(t.b) + len(content))
		return nil
	}
	width := 0
	if !k.plain && len(k.indexes) > 0 {
		n := len(k.numbers) + len(k.ends)
		width = bits.Len(uint(n - 1))
		info.dictionary, info.encodings = 0, append(info.encodings, encodingIndexes)
		t := &thrift{}
		t.begin(0)
		t.i32(1, 2)
		if err := page(t, k.plainValues(nil, 0, n), func(t *thrift) {
			t.begin(7)
			t.i32(1, int64(n))
			t.i32(2, encodingPlain)
			t.end()
		}); err != nil {
			return nil, info, err
		}
	}
	info.data = int64(len(out))
	for row, at := 0, 0; row < len(k.present); {
		from, first, size := row, at, 0
		for row < len(k.present) && row-from < pageRows && size < pageBytes {
			if k.present[row] == 1 {
				switch {
				case !k.plain:
					size += (width + 7) / 8
				case k.bytes():
					size += k.ends[at] - start(k.ends, at) + 4
				default:
					size += k.unit
				}
				at++
			}
			row++
		}
		levels := appendHybrid(make([]byte, 4, size+(row-from)/8+64), row-from, 1, func(i int) uint32 { return uint32(k.present[from+i]) })
		binary.LittleEndian.PutUint32(levels, uint32(len(levels)-4))
		content, encoding := levels, encodingPlain
		if k.plain {
			content = k.plainValues(content, first, at)
		} else if width > 0 || len(k.indexes) > 0 {
			encoding = encodingIndexes
			content = appendHybrid(append(content, byte(width)), at-first, width, func(i int) uint32 { return k.indexes[first+i] })
		}
		t := &thrift{}
		t.begin(0)
		t.i32(1, 0)
		if err := page(t, content, func(t *thrift) {
			t.begin(5)
			t.i32(1, int64(row-from))
			t.i32(2, int64(encoding))
			t.i32(3, encodingRLE)
			t.i32(4, encodingRLE)
			t.end()
		}); err != nil {
			return nil, info, err
		}
	}
	info.size = int64(len(out))
	k.bounds(&info)
	return out, info, nil
}

func (k *chunk) bounds(info *chunkInfo) {
	if !k.some || k.unbounded {
		return
	}
	switch {
	case k.bytes():
		if k.column.Type == JSON || k.column.Type == String && (!utf8.Valid(k.lowText) || !utf8.Valid(k.highText)) {
			return
		}
		info.low, info.high = bytes.Clone(k.lowText), bytes.Clone(k.highText)
	case k.unit == 4:
		info.low, info.high = binary.LittleEndian.AppendUint32(nil, uint32(k.low)), binary.LittleEndian.AppendUint32(nil, uint32(k.high))
	default:
		info.low, info.high = binary.LittleEndian.AppendUint64(nil, k.low), binary.LittleEndian.AppendUint64(nil, k.high)
	}
	info.bounded = true
}

// plainValues appends values, or entries of the dictionary, as they are.
func (k *chunk) plainValues(b []byte, from, to int) []byte {
	switch {
	case k.kind == physicalFixed:
		return append(b, k.data[start(k.ends, from):start(k.ends, to)]...)
	case k.kind == physicalBytes:
		for i := from; i < to; i++ {
			s := k.data[start(k.ends, i):k.ends[i]]
			b = append(binary.LittleEndian.AppendUint32(b, uint32(len(s))), s...)
		}
	case k.unit == 4:
		for _, n := range k.numbers[from:to] {
			b = binary.LittleEndian.AppendUint32(b, uint32(n))
		}
	default:
		for _, n := range k.numbers[from:to] {
			b = binary.LittleEndian.AppendUint64(b, n)
		}
	}
	return b
}

// appendHybrid writes n numbers of so many bits in Parquet's mixture of runs of the same
// number and groups of eight that are packed.
func appendHybrid(b []byte, n, width int, at func(int) uint32) []byte {
	run := func(i int) int { // how often the number at i repeats
		j := i + 1
		for j < n && at(j) == at(i) {
			j++
		}
		return j - i
	}
	for i := 0; i < n; {
		if r := run(i); r >= 8 {
			b = binary.AppendUvarint(b, uint64(r)<<1)
			for v, k := at(i), 0; k < (width+7)/8; k++ {
				b = append(b, byte(v>>(8*k)))
			}
			i += r
			continue
		}
		from := i
		for i < n && (i == from || run(i) < 8) {
			i += 8
		}
		groups := (i - from) / 8
		b = binary.AppendUvarint(b, uint64(groups)<<1|1)
		var hold uint64
		held := 0
		for j := from; j < i; j++ {
			if j < n {
				hold |= uint64(at(j)) << held
			}
			for held += width; held >= 8; held -= 8 {
				b = append(b, byte(hold))
				hold >>= 8
			}
		}
	}
	return b
}
