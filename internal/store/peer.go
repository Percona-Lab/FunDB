package store

import (
	"bufio"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Peers lets the servers of a keyspace share row locks. Each lock belongs to
// one server, which the hash of its key and the list of servers determine, and
// the others ask that server for it. The list is in FoundationDB, with leases
// like those of locks on names.
//
// Nothing here has to be reliable, because FoundationDB decides which
// transactions may commit. If a server cannot be reached, transactions go on
// without its locks; if two servers disagree about the list, a lock can be held
// twice. Some transactions then fail that could have waited.
type Peers struct {
	db    *DB
	id    uint64
	token []byte // what other servers have to know to connect
	addr  string

	members atomic.Pointer[[]*peer] // of all servers, this one included
	number  atomic.Uint64           // of transactions
	looks   atomic.Int64            // how long it takes to look for a deadlock, on average

	listener net.Listener
	left     chan struct{} // closed by Leave

	mu     sync.Mutex
	guests map[net.Conn]bool
	waits  map[uint64]lockPlace // what transactions of this server wait for
}

// lockPlace is a lock and the server it belongs to.
type lockPlace struct {
	server uint64
	name   string
}

const (
	peerRenewal  = time.Second
	peerTimeout  = 2 * time.Second // to connect, and for answers that need no waiting
	peerPause    = time.Second     // before connecting again
	lockNameSize = 16
)

// lockName is what a lock is called among servers. It does not show the key.
func lockName(key string) string {
	h := sha256.Sum256([]byte(key))
	return string(h[:lockNameSize])
}

// Join makes this server share locks with the others of its keyspace. It
// accepts their connections on l, which they reach at addr.
func (d *DB) Join(l net.Listener, addr string) error {
	var id [8]byte
	p := &Peers{db: d, addr: addr, token: make([]byte, 32), waits: map[uint64]lockPlace{}, guests: map[net.Conn]bool{}, listener: l, left: make(chan struct{})}
	rand.Read(id[:])
	rand.Read(p.token)
	p.id = binary.BigEndian.Uint64(id[:]) | 1 // not 0
	p.members.Store(&[]*peer{{id: p.id}})
	if err := p.renew(); err != nil {
		return err
	}
	go p.accept(l)
	go func() {
		for {
			select {
			case <-time.After(peerRenewal):
			case <-p.left:
				return
			}
			if err := p.renew(); err != nil {
				slog.Warn("cannot renew the entry in the list of servers", "error", err)
			}
		}
	}()
	d.peers = p
	return nil
}

// Leave ends sharing locks at once, without a word to the other servers.
func (p *Peers) Leave() {
	if p == nil {
		return
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	select {
	case <-p.left:
		return
	default:
	}
	close(p.left)
	p.listener.Close()
	for c := range p.guests {
		c.Close()
	}
	// Nobody can look here any more for deadlocks, so nobody is to wait either for
	// the transactions that go on.
	for _, m := range *p.members.Load() {
		m.close(errors.New("this server has left"))
	}
}

// Count returns how many servers share locks.
func (p *Peers) Count() int {
	if p == nil {
		return 0
	}
	return len(*p.members.Load())
}

// Peers returns how this server shares locks, nil if it does not.
func (d *DB) Peers() *Peers { return d.peers }

// renew extends the lease of this server and reads the list of all.
func (p *Peers) renew() error {
	type entry struct{ addr, token string }
	var found map[uint64]entry
	prefix := p.db.ks.peers()
	err := p.db.names(func(t *Txn) error {
		found = map[uint64]entry{}
		now, err := t.tr.GetReadVersion().Get()
		if err != nil {
			return err
		}
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			k, err1 := tuple.Unpack(kv.Key[len(prefix):])
			v, err2 := tuple.Unpack(kv.Value)
			if err1 != nil || err2 != nil || len(k) != 1 || len(v) != 3 {
				return errors.New("bad entry in the list of servers")
			}
			b, _ := k[0].([]byte)
			addr, _ := v[0].(string)
			token, _ := v[1].([]byte)
			until, _ := v[2].(int64)
			if len(b) != 8 {
				return errors.New("bad entry in the list of servers")
			}
			if until < now {
				t.clear(kv.Key)
			} else {
				found[binary.BigEndian.Uint64(b)] = entry{addr, string(token)}
			}
		}
		t.set(p.db.ks.key("v", binary.BigEndian.AppendUint64(nil, p.id)), tuple.Tuple{p.addr, p.token, now + nameLockVersions}.Pack())
		return nil
	})
	if err != nil {
		return err
	}
	found[p.id] = entry{}
	old, list := *p.members.Load(), []*peer(nil)
	for _, m := range old {
		if _, ok := found[m.id]; ok {
			list = append(list, m)
			delete(found, m.id)
		} else {
			m.close(errors.New("the server is gone"))
		}
	}
	for id, e := range found {
		list = append(list, &peer{home: p, id: id, addr: e.addr, token: e.token})
	}
	if len(found) > 0 || len(list) != len(old) {
		slices.SortFunc(list, func(a, b *peer) int { return cmpUint(a.id, b.id) })
		p.members.Store(&list)
		slog.Info("servers that share row locks", "number", len(list))
	}
	return nil
}

func cmpUint(a, b uint64) int {
	switch {
	case a < b:
		return -1
	case a > b:
		return 1
	}
	return 0
}

// owner returns the server that a lock belongs to: the one whose id has the
// highest hash together with the name, so that a server that comes or goes
// changes the owner of its share of locks only.
func (p *Peers) owner(name string) *peer {
	list := *p.members.Load()
	if len(list) == 1 {
		return list[0]
	}
	n := binary.LittleEndian.Uint64([]byte(name[:8]))
	var best *peer
	var high uint64
	for _, m := range list {
		h := (n ^ m.id) * 0x9E3779B97F4A7C15
		h ^= h >> 32
		h *= 0xD6E8FEB86659FD93
		h ^= h >> 32
		if best == nil || h > high {
			best, high = m, h
		}
	}
	return best
}

func (p *Peers) waiting(number uint64, at lockPlace) {
	p.mu.Lock()
	p.waits[number] = at
	p.mu.Unlock()
}

func (p *Peers) waited(number uint64) {
	p.mu.Lock()
	delete(p.waits, number)
	p.mu.Unlock()
}

// identify gives t an identity that all servers know it by.
func (p *Peers) identify(t *Txn) {
	t.held.tell(t.Session)
	if t.held.id.server == 0 {
		t.held.id = txnID{p.id, p.number.Add(1)}
	}
}

// acquire is lockTable.acquire for the lock table of all servers.
func (p *Peers) acquire(t *Txn, name string, wait bool) (waited bool, changed int64, err error) {
	p.identify(t)
	m := p.owner(name)
	if m.id != p.id {
		if !wait {
			return m.acquire(t, name, wait)
		}
		done := t.waits()
		defer func() { done(waited) }()
		return m.acquire(t, name, wait)
	}
	l := p.db.locks
	k, w, err := l.request(&t.held, name, wait)
	if w != nil {
		p.waiting(t.held.id.number, lockPlace{p.id, name})
		done := t.waits()
		err = l.wait(&t.held, k, w, limits{wait: t.LockWait, stop: t.Stop, circle: func() bool { return p.circle(t.held.id, name) }, looks: &p.looks})
		p.waited(t.held.id.number)
		done(true)
	}
	return w != nil, l.slot(name).Load(), err
}

// holder returns who has a lock of this server.
func (p *Peers) holder(name string) (id txnID) {
	l := p.db.locks
	l.mu.Lock()
	defer l.mu.Unlock()
	if k := l.locks[name]; k != nil {
		id = k.owner.id
	}
	return id
}

// circle reports whether id, which waits for a lock of this server, waits for
// itself, and is the one of the circle that has to give up. If that is another
// one, circle tells it to look: all come to the same conclusion.
func (p *Peers) circle(id txnID, name string) bool {
	// Locks change hands while this looks at them. What it sees twice is real.
	last, _ := p.follow(id, name)
	if last.server == 0 {
		return false
	}
	again, at := p.follow(id, name)
	if again != last || last == id {
		return again == id
	}
	if at.server == p.id {
		p.db.locks.look(last, at.name)
	} else if m := p.member(at.server); m != nil {
		m.look(last, at.name)
	}
	return false
}

// follow returns the last transaction of the circle that id is in and what it waits
// for, or none.
func (p *Peers) follow(id txnID, name string) (last txnID, waits lockPlace) {
	last, waits = id, lockPlace{p.id, name}
	next := p.holder(name)
	for range 50 {
		if next.server == 0 {
			break
		}
		if next == id {
			return last, waits
		}
		at, ok := p.placeOf(next)
		if !ok {
			break
		}
		if last.less(next) {
			last, waits = next, at
		}
		if at.server == p.id {
			next = p.holder(at.name)
		} else if m := p.member(at.server); m != nil {
			next = m.holder(at.name)
		} else {
			break
		}
	}
	return txnID{}, lockPlace{}
}

// placeOf returns the lock that a transaction waits for.
func (p *Peers) placeOf(id txnID) (lockPlace, bool) {
	if id.server == p.id {
		p.mu.Lock()
		defer p.mu.Unlock()
		at, ok := p.waits[id.number]
		return at, ok
	}
	if m := p.member(id.server); m != nil {
		return m.placeOf(id.number)
	}
	return lockPlace{}, false
}

func (p *Peers) member(id uint64) *peer {
	for _, m := range *p.members.Load() {
		if m.id == id && id != p.id {
			return m
		}
	}
	return nil
}

// Messages are a length of 4 bytes, a kind, and for all but askHello, askRelease,
// askCancel and askLook a number that the answer repeats.
const (
	askHello   = iota // token, id of the server
	askLock           // transaction, wait or not, names: answers a state per name and the version of the last change
	askRelease        // transaction, version
	askCancel         // number of the askLock that is not of interest any more
	askPlace          // transaction: answers what it waits for
	askHolder         // name: answers who has the lock
	askLook           // number and server of a transaction, name of the lock that it waits for: no answer
)

// What an askLock comes to, per name.
const (
	lockGranted = iota
	lockWaited  // granted after waiting
	lockTaken
	lockCircle
)

const maxMessage = 1 << 20

// peer is another server, as this one sees it. It connects when needed.
type peer struct {
	home  *Peers
	id    uint64
	addr  string
	token string

	mu      sync.Mutex
	conn    *peerConn
	retryAt time.Time
}

var errPeer = errors.New("no connection to the server that has the lock")

// peerConn is a connection that asks. Answers can come in any order.
type peerConn struct {
	net.Conn
	out chan []byte

	mu      sync.Mutex
	next    uint64
	answers map[uint64]chan []byte
	err     error
}

func (m *peer) connect() (*peerConn, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.conn != nil && m.conn.failed() == nil {
		return m.conn, nil
	}
	if time.Now().Before(m.retryAt) {
		return nil, errPeer
	}
	c, err := net.DialTimeout("tcp", m.addr, peerTimeout)
	if err != nil {
		m.retryAt = time.Now().Add(peerPause)
		slog.Warn("cannot reach a server that shares row locks", "address", m.addr, "error", err)
		return nil, errPeer
	}
	pc := &peerConn{Conn: c, out: make(chan []byte, 256), answers: map[uint64]chan []byte{}}
	hello := append([]byte{askHello}, m.token...)
	pc.out <- binary.BigEndian.AppendUint64(hello, m.home.id)
	go func() { pc.fail(writeMessages(c, pc.out, nil)) }()
	go func() { pc.fail(pc.read()) }()
	m.conn = pc
	return pc, nil
}

func (m *peer) close(err error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.conn != nil {
		m.conn.fail(err)
	}
	m.retryAt = time.Now().Add(time.Hour)
}

func (c *peerConn) failed() error {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.err
}

// fail ends the connection. Those who wait for an answer get none.
func (c *peerConn) fail(err error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.err != nil {
		return
	}
	if c.err = err; err == nil {
		c.err = io.EOF
	}
	c.Close()
	for _, a := range c.answers {
		close(a)
	}
	c.answers = nil
	close(c.out)
}

// send queues a message without waiting for anything but room.
func (c *peerConn) send(b []byte) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.err != nil {
		return
	}
	select {
	case c.out <- b:
	default:
		// The other side does not keep up. It is better to have no locks than
		// to stop here.
		go c.fail(errors.New("the server does not answer"))
	}
}

func (c *peerConn) ask(kind byte, body []byte) (number uint64, answer <-chan []byte) {
	a := make(chan []byte, 1)
	c.mu.Lock()
	if c.err != nil {
		c.mu.Unlock()
		close(a)
		return 0, a
	}
	c.next++
	n := c.next
	c.answers[n] = a
	c.mu.Unlock()
	c.send(append(binary.BigEndian.AppendUint64([]byte{kind}, n), body...))
	return n, a
}

func (c *peerConn) forget(number uint64) {
	c.mu.Lock()
	delete(c.answers, number)
	c.mu.Unlock()
}

func (c *peerConn) read() error {
	r := bufio.NewReader(c)
	for {
		b, err := readMessage(r)
		if err != nil {
			return err
		}
		if len(b) < 9 {
			return errors.New("bad answer")
		}
		n := binary.BigEndian.Uint64(b[1:])
		c.mu.Lock()
		if a := c.answers[n]; a != nil {
			delete(c.answers, n)
			a <- b[9:]
		}
		c.mu.Unlock()
	}
}

func readMessage(r *bufio.Reader) ([]byte, error) {
	var size [4]byte
	if _, err := io.ReadFull(r, size[:]); err != nil {
		return nil, err
	}
	n := binary.BigEndian.Uint32(size[:])
	if n == 0 || n > maxMessage {
		return nil, fmt.Errorf("message of %d bytes", n)
	}
	b := make([]byte, n)
	_, err := io.ReadFull(r, b)
	return b, err
}

// writeMessages sends what comes together as one packet, until out or done is
// closed.
func writeMessages(c net.Conn, out <-chan []byte, done <-chan struct{}) error {
	w := bufio.NewWriter(c)
	for {
		var b []byte
		more := false
		select {
		case b, more = <-out:
		case <-done:
		}
		if !more {
			return nil
		}
		for more {
			var size [4]byte
			binary.BigEndian.PutUint32(size[:], uint32(len(b)))
			w.Write(size[:])
			if _, err := w.Write(b); err != nil {
				return err
			}
			select {
			case b, more = <-out:
			default:
				more = false
			}
		}
		if err := w.Flush(); err != nil {
			return err
		}
	}
}

// quick asks something that needs no waiting.
func (m *peer) quick(kind byte, body []byte) []byte {
	c, err := m.connect()
	if err != nil {
		return nil
	}
	n, a := c.ask(kind, body)
	t := time.NewTimer(peerTimeout)
	defer t.Stop()
	select {
	case b := <-a:
		return b
	case <-t.C:
		c.forget(n)
		return nil
	}
}

func (m *peer) holder(name string) txnID {
	if b := m.quick(askHolder, []byte(name)); len(b) == 16 {
		return txnID{binary.BigEndian.Uint64(b), binary.BigEndian.Uint64(b[8:])}
	}
	return txnID{}
}

func (m *peer) look(id txnID, name string) {
	if c, err := m.connect(); err == nil {
		b := binary.BigEndian.AppendUint64([]byte{askLook}, id.number)
		c.send(append(binary.BigEndian.AppendUint64(b, id.server), name...))
	}
}

func (m *peer) placeOf(number uint64) (lockPlace, bool) {
	b := m.quick(askPlace, binary.BigEndian.AppendUint64(nil, number))
	if len(b) != 8+lockNameSize {
		return lockPlace{}, false
	}
	return lockPlace{binary.BigEndian.Uint64(b), string(b[8:])}, true
}

// acquire asks m for a lock. If that fails, the transaction goes on without.
func (m *peer) acquire(t *Txn, name string, wait bool) (waited bool, changed int64, err error) {
	c, err := m.connect()
	if err != nil {
		return false, 0, nil
	}
	if !slices.Contains(t.asked, m) {
		t.asked = append(t.asked, m)
	}
	id := t.held.id.number
	if wait {
		m.home.waiting(id, lockPlace{m.id, name})
		defer m.home.waited(id)
	}
	n, a := c.ask(askLock, lockRequest(id, wait, name))
	limit := t.LockWait
	if limit == 0 {
		limit = lockWaitTimeout
	}
	if !wait {
		limit = peerTimeout
	}
	timer := time.NewTimer(limit)
	defer timer.Stop()
	select {
	case b := <-a:
		if len(b) != 9 {
			return false, 0, nil // the connection is gone
		}
		changed = int64(binary.BigEndian.Uint64(b))
		switch b[8] {
		case lockTaken:
			return false, changed, ErrLockNoWait
		case lockCircle:
			t.held.victim = true
			return true, changed, errDeadlock
		}
		return b[8] == lockWaited, changed, nil
	case <-timer.C:
		if !wait {
			c.forget(n)
			return false, 0, nil
		}
		err = ErrLockTimeout
	case <-t.Stop:
		err = ErrInterrupted
	}
	c.forget(n)
	c.send(binary.BigEndian.AppendUint64([]byte{askCancel}, n))
	return true, 0, err
}

func lockRequest(number uint64, wait bool, names ...string) []byte {
	b := binary.BigEndian.AppendUint64(nil, number)
	if wait {
		b = append(b, 1)
	} else {
		b = append(b, 0)
	}
	for _, n := range names {
		b = append(b, n...)
	}
	return b
}

func (m *peer) release(number uint64, version int64) {
	m.mu.Lock()
	c := m.conn
	m.mu.Unlock()
	if c != nil {
		b := binary.BigEndian.AppendUint64([]byte{askRelease}, number)
		c.send(binary.BigEndian.AppendUint64(b, uint64(version)))
	}
}

// question is one that asks a server for several locks, if they are free.
type question struct {
	answer  <-chan []byte
	names   int
	states  []byte // of each lock; nil if there was no answer
	changed int64  // version of the last change of a row that was locked
	known   bool
}

// lockAsked is a lock that was asked for without waiting for the answer.
type lockAsked struct {
	name string
	q    *question
	n    int // which lock of the question
}

// ask asks for the locks with the given names, with one message per server.
func (p *Peers) ask(t *Txn, names []string) []lockAsked {
	p.identify(t)
	out := make([]lockAsked, len(names))
	type message struct {
		m     *peer
		q     *question
		names []string
	}
	var list []*message
	for i, n := range names {
		m := p.owner(n)
		j := slices.IndexFunc(list, func(x *message) bool { return x.m == m })
		if j < 0 {
			j, list = len(list), append(list, &message{m: m, q: &question{}})
		}
		x := list[j]
		out[i] = lockAsked{n, x.q, x.q.names}
		x.names, x.q.names = append(x.names, n), x.q.names+1
	}
	for _, x := range list {
		if x.m.id == p.id {
			x.q.known = true
			for _, n := range x.names {
				state := byte(lockGranted)
				if _, _, err := p.db.locks.request(&t.held, n, false); err != nil {
					state = lockTaken
				} else {
					x.q.changed = max(x.q.changed, p.db.locks.slot(n).Load())
				}
				x.q.states = append(x.q.states, state)
			}
		} else if c, err := x.m.connect(); err != nil {
			x.q.known = true
		} else {
			if !slices.Contains(t.asked, x.m) {
				t.asked = append(t.asked, x.m)
			}
			_, x.q.answer = c.ask(askLock, lockRequest(t.held.id.number, false, x.names...))
		}
	}
	return out
}

// taken waits for the answer and tells whether another transaction has the lock.
// If there is no answer, the transaction goes on without the lock.
func (a lockAsked) taken(stop <-chan struct{}) bool {
	q := a.q
	if !q.known {
		timer := time.NewTimer(peerTimeout)
		defer timer.Stop()
		q.known = true
		select {
		case b := <-q.answer:
			if len(b) == 8+q.names {
				q.changed, q.states = int64(binary.BigEndian.Uint64(b)), b[8:]
			}
		case <-timer.C:
		case <-stop:
		}
	}
	return a.n < len(q.states) && q.states[a.n] == lockTaken
}

// accept serves other servers.
func (p *Peers) accept(l net.Listener) {
	for {
		c, err := l.Accept()
		if err != nil {
			if errors.Is(err, net.ErrClosed) {
				return
			}
			time.Sleep(100 * time.Millisecond)
			continue
		}
		p.mu.Lock()
		p.guests[c] = true
		p.mu.Unlock()
		go func() {
			defer func() {
				p.mu.Lock()
				delete(p.guests, c)
				p.mu.Unlock()
			}()
			if err := p.serve(c); err != nil && !errors.Is(err, io.EOF) && !errors.Is(err, net.ErrClosed) {
				slog.Warn("connection of a server that shares row locks ended", "address", c.RemoteAddr().String(), "error", err)
			}
			c.Close()
		}()
	}
}

// guest is the server at the other end of an accepted connection.
type guest struct {
	home *Peers
	id   uint64
	out  chan []byte
	done chan struct{} // closed when it is gone
	deaf chan struct{} // closed when no more answers can be sent

	mu      sync.Mutex
	holders map[uint64]*lockHolder   // its transactions with locks here
	waits   map[uint64]chan struct{} // by number of the question; closed to give up
}

func (g *guest) answer(b []byte) {
	select {
	case g.out <- b:
	case <-g.deaf:
	}
}

func (p *Peers) serve(c net.Conn) error {
	r := bufio.NewReader(c)
	c.SetReadDeadline(time.Now().Add(5 * time.Second))
	b, err := readMessage(r)
	if err != nil {
		return err
	}
	if len(b) != 1+len(p.token)+8 || b[0] != askHello || subtle.ConstantTimeCompare(b[1:1+len(p.token)], p.token) != 1 {
		return errors.New("it does not know the token")
	}
	c.SetReadDeadline(time.Time{})
	g := &guest{home: p, id: binary.BigEndian.Uint64(b[1+len(p.token):]), out: make(chan []byte, 256), done: make(chan struct{}), deaf: make(chan struct{}),
		holders: map[uint64]*lockHolder{}, waits: map[uint64]chan struct{}{}}
	go func() {
		defer close(g.deaf)
		if writeMessages(c, g.out, g.done) != nil {
			c.Close()
		}
	}()
	defer func() {
		close(g.done)
		<-g.deaf
		g.mu.Lock()
		defer g.mu.Unlock()
		for _, h := range g.holders {
			p.db.locks.release(h, 0)
		}
		g.holders = nil
	}()
	for {
		b, err := readMessage(r)
		if err != nil {
			return err
		}
		if err := g.serve(b); err != nil {
			return err
		}
	}
}

func (g *guest) serve(b []byte) error {
	p := g.home
	bad := errors.New("bad message")
	if len(b) < 9 {
		return bad
	}
	kind, n, b := b[0], binary.BigEndian.Uint64(b[1:]), b[9:]
	reply := func(body ...byte) { g.answer(append(binary.BigEndian.AppendUint64([]byte{kind}, n), body...)) }
	switch kind {
	case askLock:
		if len(b) < 9+lockNameSize || (len(b)-9)%lockNameSize != 0 || b[8] == 1 && len(b) != 9+lockNameSize {
			return bad
		}
		g.lock(binary.BigEndian.Uint64(b), b[8] == 1, string(b[9:]), n, reply)
	case askRelease:
		if len(b) != 8 {
			return bad
		}
		g.mu.Lock()
		h := g.holders[n]
		delete(g.holders, n)
		g.mu.Unlock()
		if h != nil {
			p.db.locks.release(h, int64(binary.BigEndian.Uint64(b)))
		}
	case askCancel:
		g.mu.Lock()
		if w := g.waits[n]; w != nil {
			delete(g.waits, n)
			close(w)
		}
		g.mu.Unlock()
	case askPlace:
		if len(b) != 8 {
			return bad
		}
		if at, ok := p.placeOf(txnID{p.id, binary.BigEndian.Uint64(b)}); ok {
			reply(append(binary.BigEndian.AppendUint64(nil, at.server), at.name...)...)
		} else {
			reply()
		}
	case askLook:
		if len(b) != 8+lockNameSize {
			return bad
		}
		p.db.locks.look(txnID{binary.BigEndian.Uint64(b), n}, string(b[8:]))
	case askHolder:
		if len(b) != lockNameSize {
			return bad
		}
		h := p.holder(string(b))
		reply(binary.BigEndian.AppendUint64(binary.BigEndian.AppendUint64(nil, h.server), h.number)...)
	default:
		return bad
	}
	return nil
}

func (g *guest) lock(number uint64, wait bool, names string, question uint64, reply func(...byte)) {
	l := g.home.db.locks
	g.mu.Lock()
	h := g.holders[number]
	if h == nil {
		h = &lockHolder{id: txnID{g.id, number}}
		g.holders[number] = h
	}
	g.mu.Unlock()
	changed, states := int64(0), []byte(nil)
	for i := 0; i < len(names); i += lockNameSize {
		name := names[i : i+lockNameSize]
		k, w, err := l.request(h, name, wait)
		if w != nil {
			stop := make(chan struct{})
			g.mu.Lock()
			g.waits[question] = stop
			g.mu.Unlock()
			go func() {
				// The other side has its own time limit.
				err := l.wait(h, k, w, limits{wait: time.Hour, stop: stop, gone: g.done, circle: func() bool { return g.home.circle(h.id, name) }, looks: &g.home.looks})
				g.mu.Lock()
				delete(g.waits, question)
				gone := g.holders == nil || g.holders[number] != h
				g.mu.Unlock()
				if gone && err == nil {
					l.release(h, 0)
				}
				state := byte(lockWaited)
				if err != nil {
					state = lockCircle // nobody waits for the answer otherwise
				}
				reply(append(binary.BigEndian.AppendUint64(nil, uint64(l.slot(name).Load())), state)...)
			}()
			return
		}
		switch {
		case err == nil:
			states = append(states, lockGranted)
			changed = max(changed, l.slot(name).Load())
		case errors.Is(err, ErrLockNoWait):
			states = append(states, lockTaken)
		default:
			states = append(states, lockCircle)
		}
	}
	reply(append(binary.BigEndian.AppendUint64(nil, uint64(changed)), states...)...)
}
