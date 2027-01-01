package sql

import (
	"crypto/rand"
	"log/slog"
	"runtime/debug"
	"sort"
	"strings"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

const (
	eventSign    = 5 * time.Second  // between signs of life while events run
	eventSilence = 15 * time.Second // after which a server counts as gone, by the clock of the one that waits
	eventLook    = time.Minute      // the longest time without looking, should a watch get lost
	eventRetry   = time.Second
	mostEvents   = 1000 // executions at the same time on one server and in one instance
)

// eventIDs are the numbers of sessions that execute events, which are not those of clients.
var eventIDs atomic.Uint64

func init() { eventIDs.Store(1 << 31) }

// scheduler executes the events of an instance, along with those of other servers. It does
// nothing until the next one is due or it is woken.
type scheduler struct {
	db      *store.DB
	log     *store.DB // describes changes for the binary log
	global  *Settings
	name    string
	ended   chan store.EventEnd
	report  []store.EventEnd // what has ended since the last round
	running map[string]*Session
	signs   map[string]*serverSign
	leaving atomic.Bool
}

// serverSign is the last sign of life of another server, and when it was new.
type serverSign struct {
	value string
	at    time.Time
}

// RunEvents executes events until done is closed.
func (g *Settings) RunEvents(db *store.DB, done <-chan struct{}) {
	describer := NewSession(db, g)
	defer describer.Close()
	x := &scheduler{db: db, log: describer.db, global: g, name: rand.Text(), ended: make(chan store.EventEnd, mostEvents), running: map[string]*Session{}, signs: map[string]*serverSign{}}
	var warned time.Time
	for {
		r, err := x.round(false)
		wake := eventRetry
		if err != nil {
			if time.Since(warned) > time.Minute {
				warned = time.Now()
				slog.Warn("cannot look after events", "error", err)
			}
		} else {
			wake = x.wake(r)
		}
		var woken chan struct{}
		if r != nil {
			woken = make(chan struct{})
			go func() {
				if r.Wait() == nil {
					close(woken)
				}
			}()
		}
		timer := time.NewTimer(wake)
		select {
		case <-timer.C:
		case <-woken:
		case e := <-x.ended:
			x.note(e)
		case <-done:
			timer.Stop()
			if r != nil {
				r.Stop()
			}
			x.leave()
			return
		}
		timer.Stop()
		if r != nil {
			r.Stop()
		}
	}
}

// note takes the end of an execution, and of others that have ended too.
func (x *scheduler) note(e store.EventEnd) {
	for {
		delete(x.running, e.Token)
		x.report = append(x.report, e)
		select {
		case e = <-x.ended:
		default:
			return
		}
	}
}

// EventClock is how much the clock for events is ahead, in tests.
var EventClock time.Duration

// round reports what has ended and starts what is due.
func (x *scheduler) round(leaving bool) (*store.EventRound, error) {
	w := store.EventWork{Server: x.name, Ended: x.report, Running: len(x.running) > 0, Calendar: nextRun, Leaving: leaving, Mine: map[string]bool{}, Ahead: EventClock}
	for token := range x.running {
		w.Mine[token] = true
	}
	for _, e := range x.report {
		w.Mine[e.Token] = true
	}
	for name, s := range x.signs {
		if time.Since(s.at) > eventSilence {
			w.Gone = append(w.Gone, name)
		}
	}
	if !leaving {
		w.Room = x.room()
	}
	_, w.Number, _ = x.db.Identity()
	r, err := x.db.EventRound(w)
	if err != nil {
		return nil, err
	}
	x.report = nil
	signs := map[string]*serverSign{}
	for name, value := range r.Others {
		s := x.signs[name]
		if s == nil || s.value != value {
			s = &serverSign{value, time.Now()}
		}
		signs[name] = s
	}
	x.signs = signs
	for _, e := range r.Final {
		x.running[e.Token] = nil
		go x.finish(e)
	}
	for _, run := range r.Runs {
		s := x.session(run)
		x.running[run.Token] = s
		go x.execute(s, run)
	}
	if len(x.running) > 0 || len(w.Ended) > 0 {
		x.global.eventsAt.Store(time.Now().UnixMicro())
	}
	return r, nil
}

// wake is for how long nothing has to be done.
func (x *scheduler) wake(r *store.EventRound) time.Duration {
	wait := eventLook
	if !r.Next.IsZero() {
		wait = min(wait, max(time.Until(r.Next)-EventClock, 0))
	}
	if r.Full {
		wait = eventRetry
	}
	if len(x.running) > 0 || len(r.Others) > 0 {
		wait = min(wait, eventSign)
	}
	return wait
}

// room is how many more executions the server and the tenant's limits allow.
func (x *scheduler) room() int {
	if x.global.Full() {
		return 0
	}
	room := max(mostEvents-len(x.running), 0)
	if m := x.global.Meter; m != nil {
		here := x.global.Connections()
		room = sort.Search(room, func(n int) bool { return !m.MayConnect(here + n) })
	}
	return room
}

// leave stops what is running. Others start over with what has not changed anything yet.
func (x *scheduler) leave() {
	x.leaving.Store(true)
	for _, s := range x.running {
		if s != nil {
			s.Kill(true)
		}
	}
	for end := time.After(3 * time.Second); len(x.running) > 0; {
		select {
		case e := <-x.ended:
			x.note(e)
		case <-end:
			slog.Warn("events were still running", "count", len(x.running))
			clear(x.running)
		}
	}
	if len(x.report) > 0 {
		if r, err := x.round(true); err != nil {
			slog.Warn("cannot report what has become of events", "error", err)
		} else {
			r.Stop()
		}
	}
}

// finish reports the last execution of an event.
func (x *scheduler) finish(e store.EventEnd) {
	for try := 0; ; try++ {
		err := x.log.EndEvent(e)
		if err == nil {
			break
		}
		if x.leaving.Load() {
			e.Released = true // so that another server does it
			break
		}
		if try == 0 {
			slog.Warn("cannot drop or disable an event that is over", "event", e.Event.Schema+"."+e.Event.Name, "error", err)
		}
		time.Sleep(eventRetry)
	}
	x.ended <- e
}

func (x *scheduler) session(run *store.EventRun) *Session {
	s := NewSession(x.db.Guarded(func(t *store.Txn) error { return t.HoldEvent(run) }), x.global)
	s.event, s.eventID = run, eventIDs.Add(1)
	s.Gone = func() bool { return false }
	s.login = Login{User: "event_scheduler", Host: "localhost", Account: store.ParseAccountName(run.Event.Definer)}
	x.global.sessions.add(s)
	return s
}

func (x *scheduler) execute(s *Session, run *store.EventRun) {
	end := store.EventEnd{EventRun: run}
	begin := time.Now()
	err := s.runEvent(run.Event)
	s.count(countEvents)
	if err != nil {
		s.count(countEventErrors)
	}
	s.Close()
	end.Micros = time.Since(begin).Microseconds()
	name := run.Event.Schema + "." + run.Event.Name
	switch {
	case err == nil:
	case strings.Contains(err.Error(), store.ErrEventRunLost.Error()):
		slog.Info("another server has taken over an event", "event", name)
	case x.leaving.Load() && s.Killed():
		end.Released = true
		end.Code, end.Error = mysql.ER_SERVER_SHUTDOWN, "The server was stopped"
	default:
		end.Code, end.Error = errorCode(err, 1105), err.Error()
		slog.Warn("event failed", "event", name, "definer", run.Event.Definer, "error", err)
	}
	if run.Final && !end.Released {
		x.finish(end)
		return
	}
	x.ended <- end
}

// runEvent does what an event says, like a procedure that its definer has called.
func (s *Session) runEvent(e *store.Event) (err error) {
	defer func() {
		if r := recover(); r != nil {
			slog.Error("panic while executing an event", "event", e.Schema+"."+e.Name, "panic", r, "stack", string(debug.Stack()))
			err = mysql.NewError(mysql.ER_UNKNOWN_ERROR, "the event has failed")
		}
	}()
	defer s.working(e.Body)()
	begin := s.observe()
	shape := s.global.shapes.find(e.Schema, e.Body, s.modes.parser)
	defer func() { s.observed(begin, shape, &ast.CallStmt{}, e.Body, nil, err) }()
	c, err := s.catalog()
	if err != nil {
		return err
	}
	a, err := s.definer(c, e.Definer)
	if err != nil {
		return err
	}
	if err := a.needSchema(store.EventPrivilege, e.Schema); err != nil {
		return err
	}
	if s.global.Accounts != nil {
		account := c.Account(a.name)
		m := s.global.Accounts.Of(account)
		if !m.Connect() {
			return mysql.NewError(mysql.ER_USER_LIMIT_REACHED, "User '"+account.Name.User+"' has exceeded the 'max_user_connections' resource (current value: "+itoa(account.Limits.Connections)+")")
		}
		s.login.Meter = m
	}
	s.acting = a.identity
	if err := s.setZone(e.Zone); err != nil {
		return err
	}
	s.settings["time_zone"] = store.StringValue(e.Zone)
	if coll, known := s.collationFor(e.Collation); known {
		s.collation, s.text = e.Collation, coll
	}
	s.useSchema(e.Schema)
	s.more = func(*mysql.Result) error { return nil } // nobody wants results
	if err := s.metered(&ast.CallStmt{}); err != nil {
		return err
	}
	p, err := s.routine(&store.Routine{Schema: e.Schema, Kind: eventKind, Name: e.Name, Body: e.Body, Mode: e.Mode})
	if err != nil {
		return err
	}
	f := &spFrame{spProgram: p}
	f.start()
	leave, err := s.within(f, e.Schema, e.Mode, e.Definer)
	if err != nil {
		return err
	}
	_, err = (&spRun{s, f}).exec(p.body)
	leave()
	return bare(err)
}

// IsEvent tells that the session executes an event.
func (s *Session) IsEvent() bool { return s.event != nil }

// EventsAt returns when events were last executed here.
func (g *Settings) EventsAt() time.Time { return time.UnixMicro(g.eventsAt.Load()) }
