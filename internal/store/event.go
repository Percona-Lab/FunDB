package store

import (
	"cmp"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"math/rand/v2"
	"slices"
	"strings"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// The definitions of events are part of the catalog. What changes with every execution is
// not, so that servers can keep their catalogs:
//
//	(ks, "m", "n", schema, name)     definition (JSON)
//	(ks, "j", "q", due, id)          when an event is due next, in microseconds -> schema and name
//	(ks, "j", "e", id)               its schedule (JSON): the same time, and when it was due last
//	(ks, "j", "h", id)               what became of its executions (JSON)
//	(ks, "j", "r", id, token)        an execution under way (JSON)
//	(ks, "j", "s", server)           sign of life of a server that has executions under way
//	(ks, "j", "o")                   event_scheduler, 1 or 0
//	(ks, "j", "w")                   changes when something may be due earlier than before
//
// Whoever executes an event that is due replaces its entry in the queue by the next one in
// the same transaction, so that only one server can do so. Its transactions commit only
// while the execution is still its own, and the first of them notes that it has begun to
// change something. If the server disappears before that, another one starts over.
//
// Tenants also have (system, "z", "j", tenant), when their first event is due, so that
// servers can start those that are not in memory. (system, "z", "jw") changes along with
// their "w".

// Event is something to be done at a time, or at intervals.
type Event struct {
	Schema string `json:"-"`

	ID         int64       `json:"id"`
	Name       string      `json:"name"`
	Body       string      `json:"body"`
	Definer    string      `json:"definer"`
	Mode       string      `json:"sql_mode"`
	Zone       string      `json:"time_zone"`
	Collation  string      `json:"collation,omitempty"` // of the connection that created it
	Comment    string      `json:"comment,omitempty"`
	Preserve   bool        `json:"preserve,omitempty"`
	Status     EventStatus `json:"status,omitempty"`
	Originator uint32      `json:"originator,omitempty"` // server that it was created on

	At *time.Time `json:"at,omitempty"` // for those that are due once, else:
	// Every is the interval in the smallest unit that Unit has, such as months for
	// YEAR_MONTH.
	Every  int64      `json:"every,omitempty"`
	Unit   string     `json:"unit,omitempty"`
	Starts *time.Time `json:"starts,omitempty"`
	Ends   *time.Time `json:"ends,omitempty"`

	Created time.Time `json:"created"`
	Altered time.Time `json:"altered"`
}

// EventStatus tells whether an event is executed.
type EventStatus string

// The states of events.
const (
	EventEnabled    EventStatus = ""
	EventDisabled   EventStatus = "DISABLED"
	EventForReplica EventStatus = "REPLICA" // it came from another server, which executes it
)

// Calendar returns when an event with an interval is due next after a time, or zero.
type Calendar func(e *Event, after time.Time) time.Time

// EventSchedule is where an event is in its schedule.
type EventSchedule struct {
	Next int64 `json:"next,omitempty"` // in microseconds, 0 for never
	Due  int64 `json:"due,omitempty"`  // when the last execution was due
	Last int64 `json:"last,omitempty"` // and when it began
}

// EventHistory tells what became of the executions of an event.
type EventHistory struct {
	Executions int64  `json:"executions,omitempty"` // that have ended
	Errors     int64  `json:"errors,omitempty"`     // of those
	Missed     int64  `json:"missed,omitempty"`     // that nobody could begin in time
	Repeated   int64  `json:"repeated,omitempty"`   // that began again on another server
	Micros     int64  `json:"micros,omitempty"`     // that the last one took
	Total      int64  `json:"total,omitempty"`      // that all took
	Code       uint16 `json:"code,omitempty"`       // of the last error
	Error      string `json:"error,omitempty"`
	Failed     int64  `json:"failed,omitempty"` // when that was
}

// EventRun is an execution.
type EventRun struct {
	ID    int64  `json:"-"`
	Token string `json:"-"`

	Server  string `json:"server"` // that does it
	Number  uint32 `json:"number"` // its server_id
	Due     int64  `json:"due"`
	Began   int64  `json:"began"`
	Started bool   `json:"started,omitempty"` // it has changed something
	Final   bool   `json:"final,omitempty"`   // the event is not due any more
	Done    bool   `json:"done,omitempty"`    // all that is left is to drop or disable the event

	Event *Event `json:"-"`
}

// EventEnd is the end of an execution.
type EventEnd struct {
	*EventRun
	Micros int64
	Code   uint16 // 0 without an error
	Error  string
	Lost   bool // it was the one of a server that is gone
	// Released tells that another server is to do it if nothing has changed yet.
	Released bool
}

// MayMiss is how late the execution of an event with an interval can begin. After that it is
// left out, as after a time in which no server was running.
const MayMiss = time.Minute

var (
	// ErrEventRunLost tells that another server has taken over an execution.
	ErrEventRunLost = errors.New("another server executes the event")
	// ErrNoEvent tells that there is no such event.
	ErrNoEvent = errors.New("no such event")
)

func (k keyspace) events() fdb.Key { return k.key("m", "n") }
func (k keyspace) event(schema, name string) fdb.Key {
	return k.key("m", "n", schema, strings.ToLower(name))
}
func (k keyspace) eventQueue() []byte { return k.key("j", "q") }
func (k keyspace) eventDue(due, id int64) fdb.Key {
	return k.key("j", "q", due, id)
}
func (k keyspace) eventSchedule(id int64) fdb.Key { return k.key("j", "e", id) }
func (k keyspace) eventHistory(id int64) fdb.Key  { return k.key("j", "h", id) }
func (k keyspace) eventRuns() []byte              { return k.key("j", "r") }
func (k keyspace) eventRun(id int64, token string) fdb.Key {
	return k.key("j", "r", id, token)
}
func (k keyspace) eventServer(server string) fdb.Key { return k.key("j", "s", server) }
func (k keyspace) eventSwitch() fdb.Key              { return k.key("j", "o") }
func (k keyspace) eventWake() fdb.Key                { return k.key("j", "w") }
func (k keyspace) tenantDue(id int64) fdb.Key        { return k.key("z", "j", id) }
func (k keyspace) tenantWake() fdb.Key               { return k.key("z", "jw") }

// Event looks up an event, whose name ignores case.
func (c *Catalog) Event(schema, name string) *Event {
	if s := c.Schemas[schema]; s != nil {
		return s.Events[strings.ToLower(name)]
	}
	return nil
}

func (d *DB) loadEvents(c *Catalog, kvs []fdb.KeyValue) error {
	for _, kv := range kvs {
		t, err := tuple.Unpack(kv.Key[len(d.ks.events()):])
		if err != nil {
			return err
		}
		schema, key := t[0].(string), t[1].(string)
		e := &Event{Schema: schema}
		if err := json.Unmarshal(kv.Value, e); err != nil {
			return fmt.Errorf("definition of event %s.%s: %w", schema, key, err)
		}
		s := c.Schemas[schema]
		if s == nil {
			return fmt.Errorf("event %s has no schema %s", key, schema)
		}
		if s.Events == nil {
			s.Events = map[string]*Event{}
		}
		s.Events[key] = e
	}
	return nil
}

// readJSON fills v with what a key has, if anything.
func (t *Txn) readJSON(k fdb.Key, v any) error {
	b, err := t.tr.Get(k).Get()
	if err != nil || b == nil {
		return err
	}
	return json.Unmarshal(b, v)
}

func (t *Txn) writeJSON(k fdb.Key, v any) error {
	b, err := json.Marshal(v)
	if err == nil {
		t.set(k, b)
	}
	return err
}

// ChangeEvent lets fn change, create or drop an event. It gets the one that has the name, or
// nil, and returns what takes its place, or nil. since is the time of the statement.
func (d *DB) ChangeEvent(schema, name string, since time.Time, cal Calendar, fn func(*Catalog, *Event) (*Event, error)) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		if c.Schemas[schema] == nil {
			return ErrNoSchema
		}
		old := c.Event(schema, name)
		now, err := fn(c, old)
		if err != nil || now == old {
			return err
		}
		if now != nil {
			if c.Schemas[now.Schema] == nil {
				return ErrNoSchema
			}
			def := *now
			if now = &def; now.ID == 0 {
				if now.ID, err = t.allocateIDs(1); err != nil {
					return err
				}
			}
		}
		if old != nil {
			t.define(Definition{Kind: EventDropped, Schema: old.Schema, Name: old.Name, Event: old})
			t.clear(d.ks.event(old.Schema, old.Name))
			if now == nil || now.ID != old.ID {
				if err := t.forgetEvent(old); err != nil {
					return err
				}
				old = nil
			}
		}
		if now != nil {
			t.define(Definition{Kind: EventCreated, Schema: now.Schema, Name: now.Name, Event: now})
			if err := t.writeJSON(d.ks.event(now.Schema, now.Name), now); err != nil {
				return err
			}
			if err := t.planEvent(old, now, since, cal); err != nil {
				return err
			}
		}
		return t.wakeForEvents(c)
	})
}

// forgetEvent removes the schedule of an event that is dropped.
func (t *Txn) forgetEvent(e *Event) error {
	ks := t.db.ks
	var s EventSchedule
	if err := t.readJSON(ks.eventSchedule(e.ID), &s); err != nil {
		return err
	}
	if s.Next != 0 {
		t.clear(ks.eventDue(s.Next, e.ID))
	}
	t.clear(ks.eventSchedule(e.ID))
	t.clear(ks.eventHistory(e.ID))
	return nil
}

func sameTime(a, b *time.Time) bool { return a == b || a != nil && b != nil && a.Equal(*b) }

// planEvent stores when an event is due next. old is what it was before, or nil.
func (t *Txn) planEvent(old, e *Event, since time.Time, cal Calendar) error {
	ks := t.db.ks
	var s EventSchedule
	if err := t.readJSON(ks.eventSchedule(e.ID), &s); err != nil {
		return err
	}
	same := old != nil && sameTime(old.At, e.At) && old.Every == e.Every && old.Unit == e.Unit && sameTime(old.Starts, e.Starts) && sameTime(old.Ends, e.Ends) &&
		(old.Zone == e.Zone || e.At != nil)
	was := s.Next
	if !same || old.Status != EventEnabled || e.Status != EventEnabled {
		if !same {
			s.Due = 0
		}
		s.Next = 0
		if e.Status == EventEnabled {
			s.Next = nextDue(e, &s, since, cal)
		}
	}
	if was != 0 {
		t.clear(ks.eventDue(was, e.ID))
	}
	return t.putSchedule(e, &s)
}

// nextDue returns when an event is due that was not since s.Due. since is about now.
func nextDue(e *Event, s *EventSchedule, since time.Time, cal Calendar) int64 {
	if e.At != nil {
		if at := e.At.UnixMicro(); at > s.Due {
			return at
		}
		return 0
	}
	if now := time.Now(); now.Sub(since).Abs() > MayMiss { // SET timestamp
		since = now
	}
	after := since.Truncate(time.Second).Add(-time.Microsecond)
	if last := time.UnixMicro(s.Due); last.After(after) {
		after = last
	}
	if next := cal(e, after); !next.IsZero() {
		return next.UnixMicro()
	}
	return 0
}

func (t *Txn) putSchedule(e *Event, s *EventSchedule) error {
	if s.Next != 0 {
		t.set(t.db.ks.eventDue(s.Next, e.ID), tuple.Tuple{e.Schema, e.Name}.Pack())
	}
	return t.writeJSON(t.db.ks.eventSchedule(e.ID), s)
}

// wakeForEvents tells the schedulers to look again.
func (t *Txn) wakeForEvents(c *Catalog) error {
	t.dirty = true
	t.tr.SetVersionstampedValue(t.db.ks.eventWake(), make([]byte, 14))
	if t.db.system != "" {
		t.tr.SetVersionstampedValue(t.db.system.tenantWake(), make([]byte, 14))
	}
	return t.noteDue(c)
}

// noteDue has the servers know when the first event of a tenant is due. Transactions that
// remove what is first have to conflict with those that add something, see EventRound.
func (t *Txn) noteDue(c *Catalog) error {
	if t.db.system == "" {
		return nil
	}
	key := t.db.system.tenantDue(t.db.tenant)
	on, err := t.eventsOn(c)
	if err != nil {
		return err
	}
	runs, err := t.tr.Snapshot().GetRange(prefixRange(t.db.ks.eventRuns()), fdb.RangeOptions{Limit: 1}).GetSliceWithError()
	if err != nil {
		return err
	}
	// Someone has to look after those under way if their server disappears.
	check := time.Now().Add(MayMiss).UnixMicro()
	if on {
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(t.db.ks.eventQueue()), fdb.RangeOptions{Limit: 1}).GetSliceWithError()
		if err != nil {
			return err
		}
		if len(kvs) > 0 {
			due, _, err := t.db.dueOf(kvs[0].Key)
			if len(runs) > 0 {
				due = min(due, check)
			}
			if err == nil {
				t.tr.Set(key, binary.BigEndian.AppendUint64(nil, uint64(due)))
			}
			return err
		}
	}
	if len(runs) > 0 {
		t.tr.Set(key, binary.BigEndian.AppendUint64(nil, uint64(check)))
		return nil
	}
	t.tr.Clear(key)
	return nil
}

func (d *DB) dueOf(k fdb.Key) (due, id int64, err error) {
	at, err := tuple.Unpack(k[len(d.ks.eventQueue()):])
	if err != nil || len(at) != 2 {
		return 0, 0, cmp.Or(err, errors.New("unknown entry in the queue of events"))
	}
	return at[0].(int64), at[1].(int64), nil
}

func (t *Txn) eventsOn(c *Catalog) (bool, error) {
	b, err := t.tr.Get(t.db.ks.eventSwitch()).Get()
	if err != nil || len(b) != 1 {
		return c.Compat != MariaDB, err // the default there
	}
	return b[0] == '1', nil
}

// EventsOn tells whether the events of the keyspace are executed.
func (d *DB) EventsOn() (on bool, err error) {
	err = d.update(func(t *Txn) error {
		c, err := t.Catalog()
		if err == nil {
			on, err = t.eventsOn(c)
		}
		return err
	})
	return on, err
}

// SwitchEvents turns the execution of events on or off, for all servers. Those that
// were due in the meantime are left out, except for what is due only once.
func (d *DB) SwitchEvents(on bool, cal Calendar) error {
	return d.update(func(t *Txn) error {
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		if d.closed != nil {
			if err := d.closed(t); err != nil {
				return err
			}
		}
		was, err := t.eventsOn(c)
		if err != nil {
			return err
		}
		value := []byte("0")
		if on {
			value[0] = '1'
		}
		t.set(d.ks.eventSwitch(), value)
		// Whoever changes an event at the same time has to see this, or fail.
		if err := t.tr.AddReadConflictKey(d.ks.version()); err != nil {
			return err
		}
		if on && !was {
			t.clearRange(prefixRange(d.ks.eventQueue()))
			now := time.Now()
			for _, s := range c.Schemas {
				for _, e := range s.Events {
					if e.Status != EventEnabled {
						continue
					}
					var s EventSchedule
					if err := t.readJSON(d.ks.eventSchedule(e.ID), &s); err != nil {
						return err
					}
					s.Next = nextDue(e, &s, now, cal)
					if err := t.putSchedule(e, &s); err != nil {
						return err
					}
				}
			}
		}
		return t.wakeForEvents(c)
	})
}

// EventWork is what a server wants to do about events.
type EventWork struct {
	Server   string // its name, which no other one has had
	Number   uint32
	Ended    []EventEnd      // which it has not reported yet
	Running  bool            // it has executions under way
	Mine     map[string]bool // their tokens, and those of what has ended
	Room     int             // for so many more
	Gone     []string        // servers that have given no sign of life for some time
	Calendar Calendar
	Leaving  bool          // it does not start anything any more
	Ahead    time.Duration // is how much its clock is, in tests
}

// EventRound is the result.
type EventRound struct {
	On    bool
	Runs  []*EventRun // for the server to execute
	Final []EventEnd  // to be reported with EndEvent
	Next  time.Time   // when something is due that was not taken, or zero
	Full  bool        // something is due that the server has no room for
	// Others are servers with executions under way, by name with their sign of life.
	Others map[string]string
	watch  *fdb.Watch
}

// Wait returns when an event may be due earlier than Next.
func (r *EventRound) Wait() error { return r.watch.Wait() }

// Stop ends Wait.
func (r *EventRound) Stop() { r.watch.Cancel() }

func (r *EventRound) due(at time.Time) {
	if r.Next.IsZero() || at.Before(r.Next) {
		r.Next = at
	}
}

const mostTaken = 100 // executions that one transaction starts

// EventRound reports the executions that have ended and starts those that are due.
func (d *DB) EventRound(w EventWork) (r *EventRound, err error) {
	ks := d.ks
	err = d.update(func(t *Txn) error {
		if r != nil {
			r.watch.Cancel()
		}
		r = &EventRound{Others: map[string]string{}}
		// Waking others conflicts with this one, see noteDue.
		if _, err := t.tr.Get(ks.eventWake()).Get(); err != nil {
			return err
		}
		r.watch = t.tr.Watch(ks.eventWake())
		now := time.Now().Add(w.Ahead)
		opts := fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}
		runs := t.tr.Snapshot().GetRange(prefixRange(ks.eventRuns()), opts)
		signs := t.tr.Snapshot().GetRange(prefixRange(ks.key("j", "s")), opts)
		queue := t.tr.Snapshot().GetRange(prefixRange(ks.eventQueue()), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll, Limit: 4 * mostTaken})
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		if r.On, err = t.eventsOn(c); err != nil {
			return err
		}
		// All that endRun reads at once, so that it does not wait for each.
		var ahead []fdb.FutureByteSlice
		for _, x := range w.Ended {
			ahead = append(ahead, t.tr.Get(ks.eventRun(x.ID, x.Token)), t.tr.Get(ks.eventHistory(x.ID)))
		}
		for _, f := range ahead {
			if _, err := f.Get(); err != nil {
				return err
			}
		}
		for _, x := range w.Ended {
			if err := t.endRun(c, x); err != nil {
				return err
			}
		}
		if w.Running {
			sign := make([]byte, 8)
			binary.BigEndian.PutUint64(sign, rand.Uint64())
			t.set(ks.eventServer(w.Server), sign)
		} else if len(w.Ended) > 0 {
			t.clear(ks.eventServer(w.Server))
		}

		// Executions of others
		kvs, err := signs.GetSliceWithError()
		if err != nil {
			return err
		}
		alive := map[string]string{}
		for _, kv := range kvs {
			if n, err := tuple.Unpack(kv.Key[len(ks.key("j", "s")):]); err == nil && len(n) == 1 {
				alive[n[0].(string)] = string(kv.Value)
			}
		}
		if kvs, err = runs.GetSliceWithError(); err != nil {
			return err
		}
		for _, kv := range kvs {
			x, err := d.runOf(kv)
			if err != nil {
				return err
			}
			switch {
			case w.Mine[x.Token], w.Leaving:
				continue
			case x.Server == w.Server, x.Server == "", slices.Contains(w.Gone, x.Server):
				// The first happens after a commit with an unknown result.
			default:
				r.Others[x.Server] = alive[x.Server]
				continue
			}
			if err := t.takeOver(c, &w, r, x, kv, now); err != nil {
				return err
			}
			if x.Server != w.Server && x.Server != "" {
				t.clear(ks.eventServer(x.Server))
			}
		}

		if !r.On || w.Leaving {
			return t.finishRound(c, w.Running || len(w.Ended) > 0)
		}
		if kvs, err = queue.GetSliceWithError(); err != nil {
			return err
		}
		var due []fdb.KeyValue
		for _, kv := range kvs {
			at, _, err := d.dueOf(kv.Key)
			if err != nil {
				return err
			}
			if at > now.UnixMicro() {
				r.due(time.UnixMicro(at))
				break
			}
			due = append(due, kv)
		}
		if len(kvs) == 4*mostTaken && r.Next.IsZero() {
			r.Next = now
		}
		// Several servers that take different ones do not disturb each other.
		rand.Shuffle(len(due), func(i, j int) { due[i], due[j] = due[j], due[i] })
		take := min(len(due), mostTaken)
		schedules := make([]fdb.FutureByteSlice, take)
		for i := range schedules {
			_, id, err := d.dueOf(due[i].Key)
			if err != nil {
				return err
			}
			schedules[i] = t.tr.Get(ks.eventSchedule(id))
		}
		taken := 0
		for i, kv := range due[:take] {
			if len(r.Runs) >= w.Room {
				r.Full = true
				break
			}
			b, err := schedules[i].Get()
			if err != nil {
				return err
			}
			if err := t.takeEvent(c, &w, r, kv, b, now); err != nil {
				return err
			}
			taken++
		}
		if taken < len(due) {
			r.Next = now
		}
		return t.finishRound(c, taken > 0 || w.Running || len(w.Ended) > 0)
	})
	if err != nil && r != nil {
		r.watch.Cancel()
	}
	return r, err
}

// finishRound commits a transaction that has only read, as the watch begins with that.
func (t *Txn) finishRound(c *Catalog, moved bool) error {
	if moved {
		if err := t.noteDue(c); err != nil {
			return err
		}
	}
	if t.dirty {
		return nil
	}
	return t.tr.Commit().Get()
}

func (d *DB) runOf(kv fdb.KeyValue) (*EventRun, error) {
	at, err := tuple.Unpack(kv.Key[len(d.ks.eventRuns()):])
	if err != nil {
		return nil, err
	}
	x := &EventRun{ID: at[0].(int64), Token: at[1].(string)}
	return x, json.Unmarshal(kv.Value, x)
}

func (t *Txn) putRun(x *EventRun) error { return t.writeJSON(t.db.ks.eventRun(x.ID, x.Token), x) }

// takeEvent starts what an entry of the queue says, and puts the next one there. b is the
// schedule of the event.
func (t *Txn) takeEvent(c *Catalog, w *EventWork, r *EventRound, kv fdb.KeyValue, b []byte, now time.Time) error {
	due, id, err := t.db.dueOf(kv.Key)
	if err != nil {
		return err
	}
	var s EventSchedule
	if b != nil {
		if err := json.Unmarshal(b, &s); err != nil {
			return err
		}
	}
	name, err := tuple.Unpack(kv.Value)
	if err != nil {
		return err
	}
	if s.Next != due { // somebody else was faster
		return nil
	}
	t.clear(kv.Key)
	e := c.Event(name[0].(string), name[1].(string))
	if e == nil || e.ID != id || e.Status != EventEnabled {
		return nil
	}
	x := &EventRun{ID: id, Token: randomToken(), Server: w.Server, Number: w.Number, Due: due, Began: now.UnixMicro(), Event: e}
	s.Next, s.Due = 0, due
	if e.At == nil {
		after := now
		if at := time.UnixMicro(due); at.After(after) {
			after = at
		}
		if next := w.Calendar(e, after); !next.IsZero() {
			s.Next = next.UnixMicro()
			r.due(next)
		}
	}
	x.Final = s.Next == 0
	late := e.At == nil && now.Sub(time.UnixMicro(due)) > MayMiss
	if !late {
		s.Last = x.Began
	}
	if err := t.putSchedule(e, &s); err != nil {
		return err
	}
	if late {
		if err := t.changeHistory(id, func(h *EventHistory) { h.Missed++ }); err != nil || !x.Final {
			return err
		}
		x.Started = true // it only has to end
		r.Final = append(r.Final, EventEnd{EventRun: x, Micros: -1})
	} else {
		r.Runs = append(r.Runs, x)
	}
	return t.putRun(x)
}

func randomToken() string {
	return tokenText(rand.Uint64()) + tokenText(rand.Uint64())
}

func tokenText(n uint64) string { return fmt.Sprintf("%016x", n) }

// takeOver goes on with an execution of a server that is gone.
func (t *Txn) takeOver(c *Catalog, w *EventWork, r *EventRound, x *EventRun, kv fdb.KeyValue, now time.Time) error {
	b, err := t.tr.Get(kv.Key).Get()
	if err != nil || b == nil {
		return err // somebody else has done it
	}
	if err := json.Unmarshal(b, x); err != nil {
		return err
	}
	e := c.eventByID(x.ID)
	if e != nil && !x.Started && r.On {
		if len(r.Runs) >= w.Room {
			r.Full = true
			return nil
		}
		again := *x
		again.Token, again.Server, again.Number, again.Began, again.Event = randomToken(), w.Server, w.Number, now.UnixMicro(), e
		t.clear(kv.Key)
		r.Runs = append(r.Runs, &again)
		if err := t.changeHistory(x.ID, func(h *EventHistory) { h.Repeated++ }); err != nil {
			return err
		}
		return t.putRun(&again)
	}
	end := EventEnd{EventRun: x, Micros: -1, Lost: true, Error: "The server that executed the event is gone"}
	if x.Done {
		end.Lost, end.Error = false, ""
	}
	if x.Final && e != nil {
		x.Event = e
		r.Final = append(r.Final, end)
		return nil
	}
	return t.endRun(c, end)
}

func (c *Catalog) eventByID(id int64) *Event {
	for _, s := range c.Schemas {
		for _, e := range s.Events {
			if e.ID == id {
				return e
			}
		}
	}
	return nil
}

func (t *Txn) changeHistory(id int64, fn func(*EventHistory)) error {
	var h EventHistory
	k := t.db.ks.eventHistory(id)
	if err := t.readJSON(k, &h); err != nil {
		return err
	}
	fn(&h)
	return t.writeJSON(k, &h)
}

// endRun removes an execution that has ended and counts it.
func (t *Txn) endRun(c *Catalog, x EventEnd) error {
	k := t.db.ks.eventRun(x.ID, x.Token)
	b, err := t.tr.Get(k).Get()
	if err != nil || b == nil { // it is not this server's any more
		return err
	}
	if now := *x.EventRun; x.Released {
		if err := json.Unmarshal(b, &now); err != nil {
			return err
		}
		if !now.Started || x.Final {
			now.Server, now.Done = "", now.Done || now.Started
			if err := t.putRun(&now); err != nil {
				return err
			}
			return t.wakeForEvents(c)
		}
	}
	t.clear(k)
	if x.Micros < 0 && !x.Lost || c.eventByID(x.ID) == nil {
		return nil
	}
	return t.changeHistory(x.ID, func(h *EventHistory) {
		h.Executions++
		if x.Micros >= 0 {
			h.Micros = x.Micros
			h.Total += x.Micros
		}
		if x.Error != "" {
			h.Errors++
			h.Code, h.Error, h.Failed = x.Code, x.Error, time.Now().UnixMicro()
		}
	})
}

// EndEvent reports the last execution of an event, which is dropped or, if it is to be
// preserved, disabled.
func (d *DB) EndEvent(x EventEnd) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		if b, err := t.tr.Get(d.ks.eventRun(x.ID, x.Token)).Get(); err != nil || b == nil {
			return err
		}
		if err := t.endRun(c, x); err != nil {
			return err
		}
		e := c.eventByID(x.ID)
		if e == nil || e.Status != EventEnabled {
			return nil
		}
		var s EventSchedule
		if err := t.readJSON(d.ks.eventSchedule(x.ID), &s); err != nil || s.Next != 0 {
			return err // it was changed and is due again
		}
		if !e.Preserve {
			t.define(Definition{Kind: EventDropped, Schema: e.Schema, Name: e.Name, Event: e})
			t.clear(d.ks.event(e.Schema, e.Name))
			return t.forgetEvent(e)
		}
		def := *e
		def.Status = EventDisabled
		return t.writeJSON(d.ks.event(e.Schema, e.Name), &def)
	})
}

// HoldEvent fails if the execution belongs to somebody else by now. Otherwise the
// transaction cannot commit once it does, and with its commit the execution has started.
func (t *Txn) HoldEvent(x *EventRun) error {
	k := t.db.ks.eventRun(x.ID, x.Token)
	b, err := t.tr.Get(k).Get()
	if err != nil {
		return err
	}
	if b == nil {
		return ErrEventRunLost
	}
	now := *x
	if err := json.Unmarshal(b, &now); err != nil || now.Started {
		return err
	}
	now.Started = true
	return t.putRun(&now)
}

// EventState is what is known about an event besides its definition.
type EventState struct {
	EventSchedule
	EventHistory
	Running int // executions under way
}

// EventStates returns it by the ids of the events.
func (d *DB) EventStates() (out map[int64]*EventState, err error) {
	err = d.update(func(t *Txn) error {
		out, err = t.EventStates()
		return err
	})
	return out, err
}

// EventStates is that of the DB as the transaction sees it.
func (t *Txn) EventStates() (map[int64]*EventState, error) {
	out := map[int64]*EventState{}
	of := func(id int64) *EventState {
		if out[id] == nil {
			out[id] = &EventState{}
		}
		return out[id]
	}
	reads := map[string][]fdb.KeyValue{}
	for _, part := range []string{"e", "h", "r"} {
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(t.db.ks.key("j", part)), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return nil, err
		}
		reads[part] = kvs
	}
	for part, kvs := range reads {
		for _, kv := range kvs {
			at, err := tuple.Unpack(kv.Key[len(t.db.ks.key("j", part)):])
			if err != nil {
				return nil, err
			}
			s := of(at[0].(int64))
			switch part {
			case "e":
				err = json.Unmarshal(kv.Value, &s.EventSchedule)
			case "h":
				err = json.Unmarshal(kv.Value, &s.EventHistory)
			default:
				s.Running++
			}
			if err != nil {
				return nil, err
			}
		}
	}
	return out, nil
}

// TenantsDue returns when the first event of each tenant is due, by id. The watch tells when
// that may have changed.
func (d *DB) TenantsDue() (due map[int64]time.Time, watch *fdb.Watch, err error) {
	prefix := d.ks.key("z", "j")
	err = d.update(func(t *Txn) error {
		if watch != nil {
			watch.Cancel()
		}
		watch = t.tr.Watch(d.ks.tenantWake())
		due = map[int64]time.Time{}
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			id, err := tuple.Unpack(kv.Key[len(prefix):])
			if err != nil || len(kv.Value) != 8 {
				return cmp.Or(err, errors.New("unknown time of a tenant's event"))
			}
			due[id[0].(int64)] = time.UnixMicro(int64(binary.BigEndian.Uint64(kv.Value)))
		}
		return t.tr.Commit().Get()
	})
	if err != nil && watch != nil {
		watch.Cancel()
	}
	return due, watch, err
}
