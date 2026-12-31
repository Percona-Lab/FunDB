package binlog

import (
	"bytes"
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"log/slog"
	"math/rand/v2"
	"sync"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/google/uuid"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Log is a server's view of the binary log.
type Log struct {
	db      *store.DB
	version string // of the server, for replicas

	mu    sync.Mutex
	epoch int64
	tail  *State
	saved savedMark
}

// New returns the log of a database.
func New(db *store.DB, serverVersion string) *Log { return &Log{db: db, version: serverVersion} }

// fatal is what a replica gets that cannot go on.
func fatal(text string) error {
	return mysql.NewError(mysql.ER_MASTER_FATAL_ERROR_READING_BINLOG, text)
}

var (
	errOff    = fatal("Binary log is not open")
	errPurged = fatal("Cannot replicate because the source purged required binary logs. Replicate the missing transactions from elsewhere, or provision a new replica from backup.")
	errFile   = fatal("Could not find first log file name in binary log index file")
)

func (l *Log) own() (id uuid.UUID, number uint32, err error) {
	text, number, err := l.db.Identity()
	if err == nil {
		id, err = uuid.Parse(text)
	}
	return id, number, err
}

// Modes of Switch, and what Mode returns.
const (
	Off  = "OFF"
	On   = "ON"
	Copy = "COPY" // on, beginning with the data that is there
)

// Mode tells whether the log is on, and whether it still copies existing data.
func (l *Log) Mode() (string, error) {
	s, err := l.db.Binlog()
	switch {
	case s.On && s.Copying:
		return Copy, err
	case s.On:
		return On, err
	}
	return Off, err
}

// Switch turns the log on or off, which concerns all servers. executed are GTIDs
// of transactions that a replica needs to have already.
func (l *Log) Switch(mode, executed string) error {
	number, file, err := l.end()
	if err != nil {
		return err
	}
	own, _, err := l.own()
	if err != nil {
		return err
	}
	return l.db.ChangeBinlog(func(s *store.Binlog) (*store.LogMark, bool, error) {
		switch {
		case mode == Off:
			s.On, s.Copying = false, false
			return nil, false, nil
		case s.On && mode == Copy && !s.Copying:
			return nil, false, mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "The binary log is on. Beginning anew with a copy of the data would end the replication of its replicas. To do so, run SET GLOBAL fundb_binlog = OFF first.")
		case s.On:
			return nil, s.Copying, nil
		}
		m := &store.LogMark{File: file + 1, Number: number + 1, Others: executed, Time: time.Now().UnixMicro()}
		if mode == Copy {
			if m.Number, m.Others = 0, ""; s.Epoch != 0 {
				own = uuid.New()
				s.UUID = own.String()
			}
		}
		s.On = true
		s.Epoch++
		return m, mode == Copy, head(m, own)
	})
}

// Reset empties the log, which goes on with the first number.
func (l *Log) Reset() error {
	own, _, err := l.own()
	if err != nil {
		return err
	}
	return l.db.ChangeBinlog(func(s *store.Binlog) (*store.LogMark, bool, error) {
		if s.Epoch == 0 {
			return nil, false, nil
		}
		if s.Copying {
			return nil, false, mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "The existing data is being copied to the binary log. To give that up, run SET GLOBAL fundb_binlog = OFF.")
		}
		s.Epoch++
		m := &store.LogMark{File: 1, Time: time.Now().UnixMicro()}
		return m, false, head(m, own)
	})
}

// end returns the last number and file of the log, if there is one.
func (l *Log) end() (number int64, file int, err error) {
	s, err := l.db.Binlog()
	if err != nil || s.Epoch == 0 {
		return 0, 0, err
	}
	st, _, err := l.Tail()
	return st.Number, st.File, err
}

// head moves a mark behind what begins its file.
func head(m *store.LogMark, own uuid.UUID) error {
	st, err := newState(m, own)
	if err == nil {
		m.Pos = st.headSize()
	}
	return err
}

// Executed returns the GTIDs of the transactions in the log and of those that
// were in it.
func (l *Log) Executed() (*mysql.MysqlGTIDSet, error) {
	none := mysql.NewMysqlGTIDSet()
	s, err := l.db.Binlog()
	if err != nil || s.Epoch == 0 {
		return &none, err
	}
	st, _, err := l.Tail()
	if err != nil {
		return nil, err
	}
	return st.Executed(), nil
}

// savedMark is when a mark was last saved, and where.
type savedMark struct {
	at   time.Time
	file int
	pos  uint32
}

const (
	markBytes = 16 << 20
	markTime  = 10 * time.Second
)

// save stores st for others if it is worth it.
func (l *Log) save(epoch int64, st *State, last *savedMark, always bool) error {
	now := time.Now()
	if !always && last.file == st.File && (last.pos == st.Pos || st.Pos-last.pos < markBytes && now.Sub(last.at) < markTime) {
		return nil
	}
	*last = savedMark{now, st.File, st.Pos}
	return l.db.SaveMark(epoch, st.mark())
}

// Tail reads the log to its end and returns what is known there.
func (l *Log) Tail() (st State, s store.Binlog, err error) {
	if s, err = l.db.Binlog(); err != nil {
		return st, s, err
	}
	if s.Epoch == 0 {
		return st, s, errOff
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.tail == nil || l.epoch != s.Epoch {
		m, err := l.db.LastLogMark(s.Epoch)
		if err != nil {
			return st, s, err
		}
		if m == nil {
			return st, s, errOff
		}
		own, _, err := l.own()
		if err != nil {
			return st, s, err
		}
		if l.tail, err = newState(m, own); err != nil {
			return st, s, err
		}
		l.epoch, l.saved = s.Epoch, savedMark{time.Now(), m.File, m.Pos}
	}
	for t := l.tail; ; {
		list, to, err := l.db.ReadLog(s.Epoch, t.Stamp)
		if err != nil {
			l.tail = nil
			return st, s, err
		}
		for _, e := range list {
			for i := range e.Items {
				t.next(&e.Items[i], 0)
			}
			if t.Stamp = e.Stamp; t.full() {
				if t.rotate(); l.save(s.Epoch, t, &l.saved, true) != nil {
					break // somebody else will do it
				}
			}
		}
		if t.Stamp = to; len(list) == 0 {
			st = *t
			st.others = t.others.Clone().(*mysql.MysqlGTIDSet)
			return st, s, nil
		}
		l.save(s.Epoch, t, &l.saved, false)
	}
}

// Purged returns the GTIDs of the transactions that the log no longer has.
func (l *Log) Purged() (*mysql.MysqlGTIDSet, error) {
	none := mysql.NewMysqlGTIDSet()
	s, err := l.db.Binlog()
	if err != nil || s.Epoch == 0 {
		return &none, err
	}
	first, err := l.first(s.Epoch, 0)
	if err != nil || first == nil {
		return &none, err
	}
	return first.Executed(), nil
}

func (l *Log) first(epoch int64, file int) (*State, error) {
	m, err := l.db.FirstMark(epoch, file)
	if err != nil || m == nil {
		return nil, err
	}
	own, _, err := l.own()
	if err != nil {
		return nil, err
	}
	return newState(m, own)
}

// File describes a file of the log.
type File struct {
	Name string
	Size uint32
}

// Files lists the files of the log.
func (l *Log) Files() (list []File, err error) {
	st, s, err := l.Tail()
	if err != nil {
		return nil, err
	}
	err = l.db.Marks(s.Epoch, func(m *store.LogMark) bool {
		if n := len(list); n == 0 || list[n-1].Name != FileName(m.File) {
			if n > 0 {
				list[n-1].Size = m.Before
			}
			list = append(list, File{Name: FileName(m.File)})
		}
		return true
	})
	if n := len(list); n > 0 {
		list[n-1].Size = st.Pos
	}
	return list, err
}

// Purge removes the files before the one with the given number, or those that
// ended before a time.
func (l *Log) Purge(file int, before time.Time) error {
	s, err := l.db.Binlog()
	if err != nil || s.Epoch == 0 {
		return err
	}
	var found *store.LogMark
	last, number := 0, 0
	err = l.db.Marks(s.Epoch, func(m *store.LogMark) bool {
		if m.File == number {
			return true
		}
		number = m.File
		if file > 0 && m.File > file || file == 0 && m.Time > before.UnixMicro() {
			return false
		}
		last++
		found = m
		return true
	})
	if err != nil || last < 2 {
		return err
	}
	return l.db.PurgeLog(s.Epoch, found)
}

// Maintain purges what has expired, and saves marks if no replica does so.
func (l *Log) Maintain(done <-chan struct{}) {
	for {
		select {
		case <-done:
			return
		case <-time.After(20*time.Second + rand.N(20*time.Second)):
		}
		s, err := l.db.Binlog()
		if err == nil && s.Epoch != 0 {
			var m *store.LogMark
			if m, err = l.db.LastLogMark(s.Epoch); err == nil && m != nil && s.On && time.Since(time.UnixMicro(m.Time)) > time.Minute {
				_, _, err = l.Tail()
			}
			if err == nil && s.Expire > 0 {
				err = l.Purge(0, time.Now().Add(-time.Duration(s.Expire)*time.Second))
			}
		}
		if err != nil && !errors.Is(err, store.ErrLogRestart) && !errors.Is(err, store.ErrLogPurged) {
			slog.Warn("cannot look after the binary log", "error", err)
		}
	}
}

// Request is what a replica asks for.
type Request struct {
	File  string
	Pos   uint32
	GTIDs *mysql.MysqlGTIDSet // what it has; nil: it asks for a position

	Server    uint32 // its server_id
	Checksum  bool
	Heartbeat time.Duration // 0 for none
	Wait      bool          // at the end for more
	Progress  *Progress     // told how far it is, may be nil
}

// Progress is how far a replica is with receiving the log. What it does with it, only the
// replica knows.
type Progress struct {
	Unsent atomic.Int64 // when the oldest transaction was committed that it lacks, in microseconds since 1970; 0 if it has all
	Sent   atomic.Int64 // bytes
}

// Headroom is how many bytes before each event are free for the caller.
const Headroom = 5

type stream struct {
	*Log
	Request
	epoch  int64
	own    uint32
	st     *State
	buf    []byte
	send   func([]byte) error
	order  order
	stamp  uint32
	server uint32
}

func (l *Log) begin(r Request) (*stream, error) {
	s, err := l.db.Binlog()
	if err != nil {
		return nil, err
	}
	if s.Epoch == 0 {
		return nil, errOff
	}
	id, number, err := l.own()
	if err != nil {
		return nil, err
	}
	var m *store.LogMark
	if r.GTIDs != nil {
		first, err := l.first(s.Epoch, 0)
		if err != nil {
			return nil, err
		}
		if first == nil {
			return nil, errOff
		}
		if !r.GTIDs.Contain(first.Executed()) {
			return nil, errPurged
		}
		end, _, err := l.Tail()
		if err != nil {
			return nil, err
		}
		if own := (*r.GTIDs)[id][mysql.Tag{}]; len(own) > 0 && own[len(own)-1].Stop > end.Number+1 {
			return nil, fatal("Replica has more GTIDs than the source has, using the source's SERVER_UUID. This may indicate that the source was reset, or that the replica belongs to another FunDB.")
		}
		m, err = l.db.LastMark(s.Epoch, 1<<30, 1<<32-1, func(m *store.LogMark) bool {
			st, err := newState(m, id)
			return err == nil && r.GTIDs.Contain(st.Executed())
		})
		if err != nil {
			return nil, err
		}
	} else {
		file := 0
		if r.File != "" {
			var ok bool
			if file, ok = FileNumber(r.File); !ok {
				return nil, errFile
			}
		}
		if r.Pos < firstPos {
			return nil, fatal("Client requested source to start replication from position < 4")
		}
		if m, err = l.db.FirstMark(s.Epoch, file); err != nil {
			return nil, err
		}
		if m == nil || file > 0 && m.File != file {
			return nil, errFile
		}
		if file > 0 {
			if later, err := l.db.LastMark(s.Epoch, file, r.Pos, nil); err != nil {
				return nil, err
			} else if later != nil && later.File == file {
				m = later
			}
		}
	}
	if m == nil {
		return nil, errPurged
	}
	st, err := newState(m, id)
	if err != nil {
		return nil, err
	}
	return &stream{Log: l, Request: r, epoch: s.Epoch, own: number, st: st, buf: make([]byte, Headroom, 64<<10)}, nil
}

// emit sends an event. pos is where it ends in the file.
func (s *stream) emit(typ byte, body []byte, pos uint32, flags uint16) error {
	// A FORMAT_DESCRIPTION event always has a checksum.
	s.buf = frame(s.buf[:Headroom], typ, body, s.server, s.stamp, pos, flags, s.Checksum || typ == formatEvent)
	return s.send(s.buf)
}

// open sends what precedes the transactions of a file. whole tells that the
// replica gets the file from its beginning.
func (s *stream) open(pos uint32, whole bool) error {
	s.stamp, s.server = 0, s.own
	if err := s.emit(rotateEvent, rotateBody(s.st.File, uint64(pos)), 0, artificial); err != nil {
		return err
	}
	s.stamp = uint32(s.st.Time / 1e6)
	format := formatBody(s.version)
	if !s.Checksum {
		format[len(format)-1] = 0
	}
	at := uint32(0)
	if whole {
		at = firstPos + headerSize + uint32(len(format)) + checksumSize
	}
	if err := s.emit(formatEvent, format, at, 0); err != nil || !whole {
		return err
	}
	return s.emit(previousEvent, s.st.previousBody(), s.st.Pos, 0)
}

// Dump sends the log to a replica until ctx ends or send fails, or up to the end
// of the log if the replica does not want to wait. send gets events with some
// room before them and must not keep them; flush is called when nothing follows
// at once.
func (l *Log) Dump(ctx context.Context, r Request, send func([]byte) error, flush func() error) error {
	s, err := l.begin(r)
	if err != nil {
		return err
	}
	if r.Progress == nil {
		r.Progress = &Progress{}
	}
	s.send = func(e []byte) error {
		r.Progress.Sent.Add(int64(len(e) - Headroom))
		return send(e)
	}
	from := uint32(0) // skip what is before
	atHead := s.st.Pos == s.st.headSize()
	pos := uint32(firstPos)
	if r.GTIDs == nil {
		from = r.Pos
		pos = r.Pos
	}
	if from <= firstPos && r.GTIDs == nil && !atHead {
		return errFile
	}
	if err := s.open(pos, atHead && from <= firstPos); err != nil {
		return err
	}
	if err := flush(); err != nil {
		return err
	}
	if from > firstPos && r.File != "" {
		if end, _, err := l.Tail(); err != nil {
			return err
		} else if from > end.Pos && s.st.File == end.File {
			return fatal("Client requested source to start replication from position > file size")
		}
	}
	saved := savedMark{time.Now(), s.st.File, s.st.Pos}
	quiet := time.Now()
	wait, idle := time.Millisecond, time.Duration(0)
	for {
		list, to, err := l.db.ReadLog(s.epoch, s.st.Stamp)
		switch {
		case ctx.Err() != nil:
			return ctx.Err()
		case errors.Is(err, store.ErrLogPurged), errors.Is(err, store.ErrLogRestart):
			return errPurged
		case err != nil:
			return err
		}
		for _, e := range list {
			for i := range e.Items {
				r.Progress.Unsent.Store(e.Items[i].Time)
				if err := s.transaction(&e.Items[i], from); err != nil {
					return err
				}
			}
			if s.st.Stamp = e.Stamp; s.st.full() {
				from = 0
				s.stamp, s.server = uint32(s.st.Time/1e6), s.own
				if err := s.emit(rotateEvent, rotateBody(s.st.File+1, firstPos), s.st.Pos+rotateSize, 0); err != nil {
					return err
				}
				s.st.rotate()
				s.order = order{}
				l.save(s.epoch, s.st, &saved, true)
				if err := s.open(firstPos, true); err != nil {
					return err
				}
			}
		}
		if s.st.Stamp = to; len(list) > 0 {
			l.save(s.epoch, s.st, &saved, false)
			if err := flush(); err != nil {
				return err
			}
			quiet, wait, idle = time.Now(), time.Millisecond, 0
			continue
		}
		r.Progress.Unsent.Store(0)
		if !r.Wait {
			return nil
		}
		if r.Heartbeat > 0 && time.Since(quiet) >= r.Heartbeat {
			s.stamp, s.server = 0, s.own
			if err := s.emit(heartbeatEvent, []byte(FileName(s.st.File)), s.st.Pos, 0); err != nil {
				return err
			}
			if err := flush(); err != nil {
				return err
			}
			quiet = time.Now()
		}
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-time.After(wait):
			most := 16 * time.Millisecond
			if idle += wait; idle > time.Second {
				most = 64 * time.Millisecond
			}
			wait = min(wait*2, most)
		}
	}
}

func (s *stream) transaction(item *store.LogItem, from uint32) error {
	at := s.st.Pos
	x := s.st.next(item, s.own)
	last, sequence := s.order.place(item)
	if s.GTIDs != nil {
		for _, i := range (*s.GTIDs)[uuid.UUID(x.source)][mysql.Tag{}] {
			if i.Start <= x.number && x.number < i.Stop {
				return nil
			}
		}
	} else if s.st.Pos <= from {
		return nil
	}
	s.server, s.stamp = x.server, uint32(item.Time/1e6)
	if item.Server != 0 && item.Server == s.Server {
		return s.returned(x, last, sequence)
	}
	event := func(typ byte, body []byte) error {
		begin := at
		if at += uint32(headerSize + len(body) + checksumSize); begin < from {
			return nil
		}
		return s.emit(typ, body, at, 0)
	}
	if err := event(gtidEvent, x.gtid(last, sequence)); err != nil {
		return err
	}
	if !item.Statement {
		if err := event(queryEvent, beginBody); err != nil {
			return err
		}
	}
	for _, e := range item.Events {
		if err := event(e.Type, e.Body); err != nil {
			return err
		}
	}
	if item.Body != nil {
		if err := s.db.ReadLogBody(s.epoch, item.Body, func(e store.LogEvent) error { return event(e.Type, e.Body) }); errors.Is(err, store.ErrLogPurged) {
			return errPurged
		} else if err != nil {
			return err
		}
	}
	if item.Statement {
		return nil
	}
	return event(xidEvent, binary.LittleEndian.AppendUint64(nil, uint64(x.xid)))
}

// returned sends a statement back to the server that it came from. That server has
// executed it already and would ignore it, but then miss a transaction of FunDB.
// So it gets an empty one with the same identity.
func (s *stream) returned(x transaction, last, sequence int64) error {
	x.item, s.server = &store.LogItem{Time: x.item.Time}, s.own
	// Only the end is a position in the file, where the replica can go on.
	if err := s.emit(gtidEvent, x.gtid(last, sequence), 0, 0); err != nil {
		return err
	}
	if err := s.emit(queryEvent, beginBody, 0, 0); err != nil {
		return err
	}
	return s.emit(xidEvent, binary.LittleEndian.AppendUint64(nil, uint64(x.xid)), s.st.Pos, 0)
}

// order finds out which transactions a replica may apply at the same time:
// those that do not change the same keys.
type order struct {
	sequence, alone int64
	keys            map[uint64]int64
}

const maxOrderKeys = 100000

func (o *order) place(item *store.LogItem) (last, sequence int64) {
	o.sequence++
	if last = o.alone; item.Alone {
		o.alone, o.keys = o.sequence, nil
		return o.sequence - 1, o.sequence
	}
	if o.keys == nil {
		o.keys = map[uint64]int64{}
	}
	for _, k := range item.Keys {
		last = max(last, o.keys[k])
	}
	if len(o.keys) > maxOrderKeys {
		o.alone, o.keys = o.sequence-1, map[uint64]int64{}
	}
	for _, k := range item.Keys {
		o.keys[k] = o.sequence
	}
	return last, o.sequence
}

const (
	copierLook    = 2 * time.Second
	copierBeat    = time.Second
	copierSilence = 6 * time.Second
)

var errOtherCopier = errors.New("another server has taken over")

// Copy copies existing data to the log if that has to be done. If the server that
// does it is silent for too long, another one takes over. See store.CopyToLog.
func (l *Log) Copy(done <-chan struct{}, order func(*store.Catalog, []*store.Table) []*store.Table) {
	id := uuid.NewString()
	var seen []byte
	at := time.Now()
	for {
		select {
		case <-done:
			return
		case <-time.After(copierLook/2 + rand.N(copierLook)):
		}
		s, err := l.db.Binlog()
		if err != nil || !s.On || !s.Copying {
			continue
		}
		now, err := l.db.SwapCopier([]byte("?"), nil)
		if err != nil {
			continue
		}
		if !bytes.Equal(now, seen) {
			seen, at = now, time.Now()
		}
		if now != nil && time.Since(at) < copierSilence {
			continue
		}
		beat, last := 0, time.Now()
		swap := func(old []byte) error {
			beat++
			note := fmt.Appendf(nil, "%s %d", id, beat)
			got, err := l.db.SwapCopier(old, note)
			if err == nil && !bytes.Equal(got, note) {
				err = errOtherCopier
			}
			seen, last = note, time.Now()
			return err
		}
		if swap(now) != nil {
			continue
		}
		slog.Info("copying the existing data to the binary log")
		rows := 0
		err = l.db.CopyToLog(s.Epoch, order, func(n int) error {
			select {
			case <-done:
				return errOtherCopier
			default:
			}
			if rows = n; time.Since(last) < copierBeat {
				return nil
			}
			return swap(seen)
		})
		if _, e := l.db.SwapCopier(seen, nil); e != nil {
			slog.Warn("cannot remove the note about copying data to the binary log", "error", e)
		}
		if err != nil {
			slog.Warn("copying data to the binary log was interrupted", "rows", rows, "error", err)
		} else {
			slog.Info("the binary log has all data", "rows", rows)
		}
	}
}
