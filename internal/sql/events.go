package sql

import (
	"cmp"
	"errors"
	"maps"
	"math"
	"slices"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Errors about events, and notes.
const (
	erEventExists    = 1537
	erNoEvent        = 1539
	erEventInterval  = 1542
	erEventEnds      = 1543
	noteEventPast    = 1544
	erSameEventName  = 1551
	erEventRecursion = 1576
	noteEventDropped = 1588
	erEventPast      = 1589
	erWrongValue     = 1525
)

const eventKind = "EVENT"

// mostInterval is the largest number of an interval.
const mostInterval = 1000000000

// eventUnit describes a unit of intervals: how many months or seconds it has. An event with
// a calendar unit keeps its time of day when the clocks change.
type eventUnit struct {
	months, seconds int64
	calendar        bool
	fields          []ast.TimeUnitType // of those with several, whose intervals are kept in the last one
	parts           []int64            // how many of the next field each of them has
	between         string             // what separates them
}

const daySeconds = 86400

var eventUnits = map[string]*eventUnit{
	"SECOND": {seconds: 1}, "MINUTE": {seconds: 60}, "HOUR": {seconds: 3600}, "DAY": {seconds: daySeconds, calendar: true}, "WEEK": {seconds: 7 * daySeconds, calendar: true},
	"MONTH": {months: 1, calendar: true}, "QUARTER": {months: 3, calendar: true}, "YEAR": {months: 12, calendar: true},
	"YEAR_MONTH":    {months: 1, calendar: true, fields: compoundUnits[ast.TimeUnitYearMonth], parts: []int64{12}, between: "-"},
	"DAY_HOUR":      {seconds: 3600, calendar: true, fields: timeFields[:2], parts: []int64{24}, between: " "},
	"DAY_MINUTE":    {seconds: 60, calendar: true, fields: timeFields[:3], parts: []int64{24, 60}, between: " :"},
	"DAY_SECOND":    {seconds: 1, calendar: true, fields: timeFields[:4], parts: []int64{24, 60, 60}, between: " ::"},
	"HOUR_MINUTE":   {seconds: 60, fields: timeFields[1:3], parts: []int64{60}, between: ":"},
	"HOUR_SECOND":   {seconds: 1, fields: timeFields[1:4], parts: []int64{60, 60}, between: "::"},
	"MINUTE_SECOND": {seconds: 1, fields: timeFields[2:4], parts: []int64{60}, between: ":"},
}

// nextRun is the store.Calendar.
func nextRun(e *store.Event, after time.Time) time.Time {
	zone, known := zoneNamed(e.Zone)
	u := eventUnits[e.Unit]
	if !known || u == nil || e.Starts == nil || e.Every <= 0 {
		return time.Time{}
	}
	next := *e.Starts
	if !next.After(after) {
		next = u.after(e.Starts.In(zone), e.Every, after.In(zone))
	}
	if next.IsZero() || e.Ends != nil && next.After(*e.Ends) {
		return time.Time{}
	}
	return next.UTC()
}

// after returns the first of the times start + n * every that is later than t.
func (u *eventUnit) after(start time.Time, every int64, t time.Time) time.Time {
	at := func(n int64) time.Time { // on the clock of the zone
		w := wallClock(start)
		if u.months > 0 {
			months := int64(w.Year())*12 + int64(w.Month()) - 1 + n*every*u.months
			y, m := int(months/12), time.Month(months%12+1)
			d := min(w.Day(), time.Date(y, m+1, 0, 0, 0, 0, 0, time.UTC).Day())
			w = time.Date(y, m, d, w.Hour(), w.Minute(), w.Second(), 0, time.UTC)
		} else {
			w = time.Unix(w.Unix()+n*every*u.seconds, 0).UTC()
		}
		return time.Date(w.Year(), w.Month(), w.Day(), w.Hour(), w.Minute(), w.Second(), 0, start.Location())
	}
	var n int64
	switch {
	case u.months > 0:
		n = (int64(t.Year()-start.Year())*12 + int64(t.Month()-start.Month())) / (every * u.months)
	case u.calendar:
		n = (wallClock(t).Unix() - wallClock(start).Unix()) / (every * u.seconds)
	default:
		step := every * u.seconds
		if next := time.Unix(start.Unix()+((t.Unix()-start.Unix())/step+1)*step, 0); next.UTC().Year() <= 9999 {
			return next
		}
		return time.Time{}
	}
	for n = max(n-1, 0); ; n++ {
		if next := at(n); next.Year() > 9999 {
			return time.Time{}
		} else if next.After(t) {
			return next
		}
	}
}

// amount returns the text of an interval, such as '1:30' for 90 minutes.
func (u *eventUnit) amount(n int64) string {
	if u.fields == nil {
		return itoa(int(n))
	}
	text := ""
	for i := len(u.parts) - 1; i >= 0; i-- {
		text = u.between[i:i+1] + itoa(int(n%u.parts[i])) + text
		n /= u.parts[i]
	}
	return "'" + itoa(int(n)) + text + "'"
}

// eventClauses is what a CREATE EVENT or ALTER EVENT says.
type eventClauses struct {
	definer                 string // "" for whoever runs the statement
	at, every, starts, ends string // expressions
	unit                    string
	preserve                *bool
	status                  *store.EventStatus
	onSlave                 bool
	comment                 *string
	body                    string
	schema, name            string // for RENAME TO
	refused                 error  // when it is executed, which a stored program may never do
}

func (p *spParser) eventExpr(x *eventClauses, stop ...string) string {
	start, depth := p.peek().at, 0
	for ; ; p.i++ {
		t := p.peek()
		if t.kind == 0 || t.kind == 'c' && t.text == ";" || depth == 0 && t.isOne(stop...) && p.at(1).text != "(" {
			break
		}
		if t.kind == 'c' && t.text == "(" {
			depth++
		} else if t.kind == 'c' && t.text == ")" {
			depth--
		}
	}
	text := strings.TrimSpace(p.text[start:p.peek().at])
	if text == "" {
		p.syntax()
	}
	nodes, err := p.s.parseSQL("SELECT " + text)
	if err != nil {
		p.fail(syntaxError(p.text[start:]))
	}
	c := &collector{}
	if nodes[0].Accept(c); c.tables && p.s.maria() {
		x.refused = mysql.NewError(1970, "CREATE/ALTER EVENT does not support subqueries or stored functions")
	} else if c.tables {
		x.refused = mysql.NewError(mysql.ER_NOT_SUPPORTED_YET, "This version of MySQL doesn't yet support 'Event schedule expressions which contain subqueries or stored function calls'")
	}
	return text
}

var afterSchedule = []string{"ENDS", "ON", "RENAME", "ENABLE", "DISABLE", "COMMENT", "DO"}

// eventClauses reads what follows the name of an event.
func (p *spParser) eventClauses(create bool) (x eventClauses) {
	start := p.i
	if create && !(p.peek().is("ON") && p.at(1).is("SCHEDULE")) {
		p.syntax()
	}
	if p.accept("ON", "SCHEDULE") {
		if p.accept("AT") {
			x.at = p.eventExpr(&x, afterSchedule[1:]...)
		} else {
			p.expect("EVERY")
			x.every = p.eventExpr(&x, append(slices.Collect(maps.Keys(eventUnits)), "MICROSECOND", "DAY_MICROSECOND", "HOUR_MICROSECOND", "MINUTE_MICROSECOND", "SECOND_MICROSECOND",
				"SQL_TSI_SECOND", "SQL_TSI_MINUTE", "SQL_TSI_HOUR", "SQL_TSI_DAY", "SQL_TSI_WEEK", "SQL_TSI_MONTH", "SQL_TSI_QUARTER", "SQL_TSI_YEAR")...)
			if x.unit = strings.TrimPrefix(strings.ToUpper(p.next().text), "SQL_TSI_"); strings.HasSuffix(x.unit, "MICROSECOND") {
				what := "MySQL"
				if p.s.maria() {
					what = "MariaDB"
				}
				p.failWith(mysql.ER_NOT_SUPPORTED_YET, "This version of "+what+" doesn't yet support 'MICROSECOND'")
			} else if eventUnits[x.unit] == nil {
				p.i--
				p.syntax()
			}
			if p.accept("STARTS") {
				x.starts = p.eventExpr(&x, afterSchedule...)
			}
			if p.accept("ENDS") {
				x.ends = p.eventExpr(&x, afterSchedule[1:]...)
			}
		}
	}
	if p.accept("ON", "COMPLETION") {
		not := p.accept("NOT")
		p.expect("PRESERVE")
		preserve := !not
		x.preserve = &preserve
	}
	if !create && p.accept("RENAME", "TO") {
		x.schema, x.name = p.qualified()
		p.eventName(x.name)
	}
	if t := p.peek(); t.isOne("ENABLE", "DISABLE") {
		p.i++
		status := store.EventEnabled
		if t.is("DISABLE") {
			if status = store.EventDisabled; p.accept("ON") {
				status = store.EventForReplica
				if x.onSlave = p.accept("SLAVE"); !x.onSlave {
					p.expect("REPLICA")
				}
			}
		}
		x.status = &status
	}
	if p.accept("COMMENT") {
		comment := p.quoted()
		x.comment = &comment
	}
	if create && !p.peek().is("DO") || !create && p.i == start && !p.peek().is("DO") {
		p.syntax()
	}
	if p.accept("DO") {
		x.body = p.body()
	}
	p.end()
	return x
}

func (p *spParser) eventName(name string) {
	if name == "" || strings.HasSuffix(name, " ") {
		p.failWith(1458, "Incorrect routine name '"+name+"'")
	}
}

// eventAt returns the point in time that an expression stands for.
func (s *Session) eventAt(what, text string) (*time.Time, error) {
	v, err := s.evaluateText(text)
	if err != nil {
		return nil, err
	}
	shown := "NULL"
	if !v.IsNull() {
		shown = v.String()
	}
	t, valid := asTime(v)
	last := int64(32536771199) // of MySQL's TIMESTAMP functions, in the year 3001
	if s.maria() {
		last = math.MaxUint32
	}
	if !valid || !t.IsRealDate() || t.Time().Year() < 1969 {
		return nil, mysql.NewError(erWrongValue, "Incorrect "+what+" value: '"+shown+"'")
	}
	at := s.utc(t).Time().Truncate(time.Second)
	if at.Unix() < 1 || at.Unix() > last {
		return nil, mysql.NewError(erWrongValue, "Incorrect "+what+" value: '"+shown+"'")
	}
	return &at, nil
}

// applyTo changes the definition of an event. past tells that it can never be due.
func (x *eventClauses) applyTo(e *store.Event, s *Session, create bool) (past bool, err error) {
	if x.refused != nil {
		return false, x.refused
	}
	now := s.now().UTC().Truncate(time.Second)
	if x.preserve != nil {
		e.Preserve = *x.preserve
	}
	if x.status != nil {
		e.Status = *x.status
	}
	if x.comment != nil {
		e.Comment = *x.comment
	}
	switch {
	case x.at != "":
		at, err := s.eventAt("AT", x.at)
		if err != nil {
			return false, err
		}
		e.At, e.Every, e.Unit, e.Starts, e.Ends = at, 0, "", nil, nil
		past = at.Before(now)
	case x.every != "":
		v, err := s.evaluateText(x.every)
		if err != nil {
			return false, err
		}
		if v.IsNull() {
			return false, mysql.NewError(erWrongValue, "Incorrect INTERVAL value: 'NULL'")
		}
		u := eventUnits[x.unit]
		n := int64(0)
		if u.fields == nil {
			if n = whole(v); v.IsText() || x.unit == "SECOND" {
				n = int64(math.Trunc(min(max(toNumber(v).Float(), -1), mostInterval+1)))
			}
		} else if n = compoundAmount(v.String(), u.fields); u.months == 0 {
			n /= 1e6 * u.seconds
		}
		if n <= 0 || n > mostInterval {
			return false, mysql.NewError(erEventInterval, "INTERVAL is either not positive or too big")
		}
		starts := &now
		if x.starts != "" {
			if starts, err = s.eventAt("STARTS", x.starts); err != nil {
				return false, err
			}
		}
		var ends *time.Time
		if x.ends != "" {
			if ends, err = s.eventAt("ENDS", x.ends); err != nil || !ends.After(*starts) {
				return false, mysql.NewError(erEventEnds, "ENDS is either invalid or before STARTS")
			}
			past = ends.Before(now)
		} else if s.maria() && e.Ends != nil && e.Ends.After(*starts) {
			ends = e.Ends // ALTER EVENT keeps it there
			past = ends.Before(now)
		}
		e.At, e.Every, e.Unit, e.Starts, e.Ends = nil, n, x.unit, starts, ends
	}
	if create || x.at != "" || x.every != "" {
		zone, err := s.systemVar("time_zone", false)
		if err != nil {
			return false, err
		}
		e.Zone = zone.String()
	}
	if x.body != "" {
		e.Body, e.Mode, e.Collation = x.body, s.modeText(), s.collation
	}
	e.Altered = now
	return past, nil
}

// createEvent reads CREATE EVENT after that word.
func (p *spParser) createEvent(definer string, quiet bool) *custom {
	schema, name := p.qualified()
	p.eventName(name)
	p.prog.name, p.prog.kind = schema+"."+name, eventKind
	x := p.eventClauses(true)
	c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		return s.createEvent(schema, name, definer, &x, quiet)
	})
	c.kind, c.create, c.ddl = eventKind, true, true
	return c
}

func (s *Session) createEvent(schema, name, definer string, x *eventClauses, quiet bool) (*mysql.Result, error) {
	c, err := s.current()
	if err != nil {
		return nil, err
	}
	if err := cmp.Or(s.accessIn(c).needSchema(store.EventPrivilege, schema), s.mayDefine(definer)); err != nil {
		return nil, err
	}
	if c.Schemas[schema] == nil {
		return nil, mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, schema)
	}
	def := store.Event{Schema: schema, Name: name, Definer: definer}
	past, err := x.applyTo(&def, s, true)
	if err != nil {
		return nil, err
	}
	def.Created = def.Altered
	if err := s.originate(&def); err != nil {
		return nil, err
	}
	s.eventWarnings(x)
	if past && !def.Preserve {
		if c.Event(schema, name) == nil {
			end := "."
			if s.maria() {
				end = ""
			}
			s.note("Note", noteEventDropped, "Event execution time is in the past and ON COMPLETION NOT PRESERVE is set. The event was dropped immediately after creation"+end)
			return ok(0, 0), nil
		}
	} else if past {
		s.note("Note", noteEventPast, "Event execution time is in the past. Event has been disabled")
		def.Status = store.EventDisabled
	}
	exists := mysql.NewError(erEventExists, "Event '"+name+"' already exists")
	err = s.db.ChangeEvent(schema, name, s.now(), nextRun, func(_ *store.Catalog, old *store.Event) (*store.Event, error) {
		if old != nil && !s.replacing {
			return old, exists
		}
		if past && !def.Preserve {
			return nil, nil
		}
		return &def, nil
	})
	if errors.Is(err, exists) && quiet {
		s.diag = nil
		s.note("Note", exists.Code, exists.Message)
		err = nil
	}
	if err != nil {
		return nil, ddlError(err, schema, name)
	}
	s.warnSwitchedOff()
	return ok(0, 0), nil
}

// originate notes where an event comes from, and that a replica does not execute it.
func (s *Session) originate(e *store.Event) error {
	if s.source != 0 {
		e.Status, e.Originator = store.EventForReplica, s.source
		return nil
	}
	id, err := s.systemVar("server_id", false)
	e.Originator = uint32(id.N)
	return err
}

func (s *Session) eventWarnings(x *eventClauses) {
	if x.onSlave && s.compat == store.MySQL97 {
		s.note("Warning", mysql.ER_WARN_DEPRECATED_SYNTAX, "'<CREATE|ALTER> EVENT ... DISABLE ON SLAVE' is deprecated and will be removed in a future release. Please use <CREATE|ALTER> EVENT ... DISABLE ON REPLICA instead")
	}
}

// warnSwitchedOff does so in MariaDB, where that is the default.
func (s *Session) warnSwitchedOff() {
	if s.maria() && s.source == 0 {
		if on, err := s.db.EventsOn(); err == nil && !on {
			s.note("Warning", 1105, "Event scheduler is switched off, use SET GLOBAL event_scheduler=ON to enable it.")
		}
	}
}

// alterEvent reads ALTER EVENT after that word.
func (p *spParser) alterEvent(definer string) *custom {
	schema, name := p.qualified()
	p.prog.name, p.prog.kind = schema+"."+name, eventKind
	x := p.eventClauses(false)
	c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) { return s.alterEvent(schema, name, definer, &x) })
	c.kind, c.ddl = eventKind, true
	return c
}

func (s *Session) alterEvent(schema, name, definer string, x *eventClauses) (*mysql.Result, error) {
	c, err := s.current()
	if err != nil {
		return nil, err
	}
	a := s.accessIn(c)
	if err := a.needSchema(store.EventPrivilege, schema); err != nil {
		return nil, err
	}
	if x.name != "" {
		if schema == x.schema && strings.EqualFold(name, x.name) {
			return nil, mysql.NewError(erSameEventName, "Same old and new event name")
		}
		if err := a.needSchema(store.EventPrivilege, x.schema); err != nil {
			return nil, err
		}
		if c.Schemas[x.schema] == nil {
			return nil, mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, x.schema)
		}
	}
	if x.name != "" && c.Event(x.schema, x.name) != nil {
		return nil, mysql.NewError(erEventExists, "Event '"+x.name+"' already exists")
	}
	if err := s.mayDefine(definer); err != nil {
		return nil, err
	}
	s.eventWarnings(x)
	noted := len(s.diag)
	err = s.db.ChangeEvent(schema, name, s.now(), nextRun, func(c *store.Catalog, old *store.Event) (*store.Event, error) {
		s.diag = s.diag[:min(noted, len(s.diag))] // of an earlier try
		if old == nil {
			return nil, mysql.NewError(erNoEvent, "Unknown event '"+name+"'")
		}
		def := *old
		if def.Definer = definer; definer == "@" { // the source does not tell who it was
			def.Definer = old.Definer
		}
		past, err := x.applyTo(&def, s, false)
		if err != nil {
			return nil, err
		}
		if err := s.originate(&def); err != nil {
			return nil, err
		}
		if x.name != "" {
			if c.Event(x.schema, x.name) != nil {
				return nil, mysql.NewError(erEventExists, "Event '"+x.name+"' already exists")
			}
			def.Schema, def.Name = x.schema, x.name
		}
		if past && !def.Preserve {
			return nil, mysql.NewError(erEventPast, "Event execution time is in the past and ON COMPLETION NOT PRESERVE is set. The event was not changed. Specify a time in the future.")
		} else if past {
			s.note("Note", noteEventPast, "Event execution time is in the past. Event has been disabled")
			def.Status = store.EventDisabled
		}
		return &def, nil
	})
	if err != nil {
		return nil, ddlError(err, schema, name)
	}
	return ok(0, 0), nil
}

func (s *Session) dropEvent(schema, name string, quiet bool) (*mysql.Result, error) {
	c, err := s.current()
	if err != nil {
		return nil, err
	}
	if err := s.accessIn(c).needSchema(store.EventPrivilege, schema); err != nil {
		return nil, err
	}
	err = s.db.ChangeEvent(schema, name, s.now(), nextRun, func(_ *store.Catalog, old *store.Event) (*store.Event, error) {
		if old == nil {
			return nil, store.ErrNoEvent
		}
		return nil, nil
	})
	if errors.Is(err, store.ErrNoEvent) || errors.Is(err, store.ErrNoSchema) {
		if !quiet {
			return nil, mysql.NewError(erNoEvent, "Unknown event '"+name+"'")
		}
		s.note("Note", 1305, "Event "+name+" does not exist")
		err = nil
	}
	return ok(0, 0), toMySQL(err)
}

// eventTime is how definitions of events show a point in time: on the event's clock.
func eventTime(e *store.Event, t *time.Time) any {
	if t == nil {
		return nil
	}
	zone, known := zoneNamed(e.Zone)
	if !known {
		zone = time.UTC
	}
	return store.DatetimeValue(wallClock(t.In(zone)), 0)
}

// eventText is CREATE EVENT.
func eventText(e *store.Event, old bool) string {
	at := func(t *time.Time) string { return "'" + eventTime(e, t).(store.Value).String() + "'" }
	text := "CREATE " + definerText(e.Definer) + " EVENT " + quoteName(e.Name) + " ON SCHEDULE "
	if e.At != nil {
		text += "AT " + at(e.At)
	} else {
		text += "EVERY " + eventUnits[e.Unit].amount(e.Every) + " " + e.Unit + " STARTS " + at(e.Starts)
		if e.Ends != nil {
			text += " ENDS " + at(e.Ends)
		}
	}
	if text += " ON COMPLETION "; !e.Preserve {
		text += "NOT "
	}
	text += "PRESERVE "
	switch e.Status {
	case store.EventEnabled:
		text += "ENABLE"
	case store.EventDisabled:
		text += "DISABLE"
	default:
		if text += "DISABLE ON REPLICA"; old {
			text = strings.TrimSuffix(text, "REPLICA") + "SLAVE"
		}
	}
	if e.Comment != "" {
		text += " COMMENT " + quoteText(e.Comment)
	}
	return text + " DO " + e.Body
}

// oldWords tells whether replicas are to be called slaves.
func (s *Session) oldWords() bool {
	words, err := s.systemVar(terminology, false)
	return s.compat != store.MySQL97 || err == nil && words.S != "NONE"
}

func (s *Session) showCreateEvent(schema, name string, binary bool) (*mysql.Result, error) {
	c, err := s.current()
	if err != nil {
		return nil, err
	}
	if err := s.accessIn(c).needSchema(store.EventPrivilege, schema); err != nil {
		return nil, err
	}
	e := c.Event(schema, name)
	if e == nil {
		return nil, mysql.NewError(erNoEvent, "Unknown event '"+name+"'")
	}
	l := fixed("Event sql_mode time_zone Create character_set_client collation_connection Database", []store.Row{
		listed(e.Name, e.Mode, e.Zone, eventText(e, s.oldWords()), charsetName, cmp.Or(e.Collation, collationName), c.Schemas[schema].Collation.String())})
	return s.list(l.rename(3, "Create Event").rename(6, "Database Collation"), &ast.ShowStmt{}, nil, binary)
}

// eventsShown are the events that somebody may see, by schema and name.
func eventsShown(a *rights, c *store.Catalog, schema string) (out []*store.Event) {
	for name, s := range c.Schemas {
		if schema != "" && name != schema || len(s.Events) == 0 || a.schema(name)&store.EventPrivilege == 0 {
			continue
		}
		out = slices.AppendSeq(out, maps.Values(s.Events))
	}
	slices.SortFunc(out, func(a, b *store.Event) int {
		return cmp.Or(strings.Compare(a.Schema, b.Schema), strings.Compare(strings.ToLower(a.Name), strings.ToLower(b.Name)))
	})
	return out
}

// statusOf is what SHOW EVENTS says about whether an event is executed.
func (s *Session) statusOf(e *store.Event, state *store.EventState) string {
	switch {
	case e.Status == store.EventForReplica && !s.oldWords():
		return "REPLICA_SIDE_DISABLED"
	case e.Status == store.EventForReplica:
		return "SLAVESIDE_DISABLED"
	case e.Status == store.EventDisabled, state != nil && state.Next == 0 && state.Running > 0: // for the last time
		return "DISABLED"
	}
	return "ENABLED"
}

// eventRow has what SHOW EVENTS and information_schema.EVENTS have in common.
func eventRow(e *store.Event) (kind string, at, every, unit, starts, ends any) {
	if e.At != nil {
		return "ONE TIME", eventTime(e, e.At), nil, nil, nil, nil
	}
	return "RECURRING", nil, eventUnits[e.Unit].amount(e.Every), e.Unit, eventTime(e, e.Starts), eventTime(e, e.Ends)
}

func (s *Session) showEvents(x *ast.ShowStmt, binary bool) (*mysql.Result, error) {
	schema := cmp.Or(x.DBName, s.schema)
	if schema == "" {
		return nil, mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
	}
	c, err := s.current()
	if err != nil {
		return nil, err
	}
	a := s.accessIn(c)
	if !strings.EqualFold(schema, "information_schema") {
		if err := a.needSchema(store.EventPrivilege, schema); err != nil {
			return nil, err
		}
	}
	var rows []store.Row
	list := eventsShown(a, c, schema)
	states, err := s.eventStates(len(list))
	if err != nil {
		return nil, err
	}
	for _, e := range list {
		kind, at, every, unit, starts, ends := eventRow(e)
		rows = append(rows, listed(e.Schema, e.Name, e.Definer, e.Zone, kind, at, every, unit, starts, ends, s.statusOf(e, states[e.ID]), int64(e.Originator),
			charsetName, cmp.Or(e.Collation, collationName), c.Schemas[e.Schema].Collation.String()))
	}
	l := fixed("Db Name Definer Time_zone Type Execute_at@ Interval_value Interval_field Starts@ Ends@ Status Originator# character_set_client collation_connection Database_Collation", rows).
		rename(3, "Time zone").rename(5, "Execute at").rename(6, "Interval value").rename(7, "Interval field").rename(14, "Database Collation")
	for _, i := range []int{5, 8, 9} {
		l.cols[i].scale = 0
	}
	l.like = 1
	return s.list(l, x, nil, binary)
}

func (s *Session) eventStates(n int) (map[int64]*store.EventState, error) {
	if n == 0 {
		return nil, nil
	}
	states, err := s.db.EventStates()
	return states, toMySQL(err)
}

// eventList is information_schema.EVENTS.
func (s *Session) eventList(a *rights, c *store.Catalog) (*listing, error) {
	list := eventsShown(a, c, "")
	states, err := s.eventStates(len(list))
	if err != nil {
		return nil, err
	}
	var rows []store.Row
	for _, e := range list {
		kind, at, every, unit, starts, ends := eventRow(e)
		preserve := "NOT PRESERVE"
		if e.Preserve {
			preserve = "PRESERVE"
		}
		var last any
		if x := states[e.ID]; x != nil && x.Last != 0 {
			t := time.UnixMicro(x.Last)
			last = eventTime(e, &t)
		}
		rows = append(rows, listed("def", e.Schema, e.Name, e.Definer, e.Zone, "SQL", e.Body, kind, at, every, unit, e.Mode, starts, ends, s.statusOf(e, states[e.ID]), preserve,
			s.local(timeOf(e.Created)), s.local(timeOf(e.Altered)), last, e.Comment, int64(e.Originator), charsetName, cmp.Or(e.Collation, collationName), c.Schemas[e.Schema].Collation.String()))
	}
	l := fixed(emptyInformation["EVENTS"], rows)
	for _, i := range []int{8, 12, 13, 16, 17, 18} {
		l.cols[i].scale = 0
	}
	return l, nil
}

// eventRuns is information_schema.FUNDB_EVENTS: what became of the executions.
func (s *Session) eventRuns(a *rights, c *store.Catalog) (*listing, error) {
	list := eventsShown(a, c, "")
	states, err := s.eventStates(len(list))
	if err != nil {
		return nil, err
	}
	micros := func(n int64) any {
		if n == 0 {
			return nil
		}
		return s.local(store.DatetimeValue(time.UnixMicro(n).UTC(), 6))
	}
	var rows []store.Row
	for _, e := range list {
		x := states[e.ID]
		if x == nil {
			x = &store.EventState{}
		}
		var last, average, code any
		if x.Executions > 0 {
			last, average = float64(x.Micros)/1000, float64(x.Total)/float64(x.Executions)/1000
		}
		if x.Errors > 0 {
			code = int64(x.Code)
		}
		rows = append(rows, listed(e.Schema, e.Name, micros(x.Next), micros(x.EventSchedule.Last), int64(x.Running), x.Executions, x.Errors, x.Missed, x.Repeated,
			last, average, code, unlessEmpty(x.Error), micros(x.Failed)))
	}
	return fixed("EVENT_SCHEMA EVENT_NAME NEXT_EXECUTION@ LAST_EXECUTION@ RUNNING# EXECUTIONS# ERRORS# MISSED# REPEATED# LAST_MS~ AVG_MS~ LAST_ERROR_NUMBER# LAST_ERROR LAST_ERROR_AT@", rows), nil
}
