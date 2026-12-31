package sql

import (
	"cmp"
	"errors"
	"reflect"
	"slices"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has the packages of MariaDB. CREATE PACKAGE says which routines others can
// call and which types they can use, CREATE PACKAGE BODY defines the routines, those
// for its own use and variables. Each session has its own values of the variables. They
// last until it ends or the package changes.

const (
	packageSpec = store.Package
	packageBody = store.PackageBody
)

// ofPackage marks the slots of the variables of the package that a routine is in.
const ofPackage = 1 << 30

// seenFrom returns a slot as a part of the program with the scope from sees it.
func (n *spScope) seenFrom(from *spScope, slot int) int {
	if n.spProgram != from.spProgram {
		return slot | ofPackage
	}
	return slot
}

// spPackage is a parsed package.
type spPackage struct {
	name       string // schema.name
	spec, body *store.Routine
	types      *spScope   // of the specification
	public     []string   // kinds and names, see routineKey
	signatures []int      // of the public ones
	prog       *spProgram // variables of the body, and its statements
	scope      *spScope   // of the body
	subs       map[string]*spSub
	frame      *spFrame
	ready      bool // the statements of the body have run
}

// signature is what the specification and the body have to agree on, which are not the
// types, as in MariaDB.
func (u *spSub) signature() int { return len(u.prog.params) }

// spSub is a routine of a package.
type spSub struct {
	pack     *spPackage
	name     string
	from     *spParser
	at       int // token where it begins
	def      *store.Routine
	prog     *spProgram
	forward  bool // declared, not yet defined
	declared bool // in the specification
}

func (p *spParser) inPackage() bool { return p.prog.kind == packageSpec || p.prog.kind == packageBody }

func (q *spPackage) typeNamed(name string) *spType { return q.types.typeNamed(name) }

// packageNamed finds a package whose types a declaration uses. Its schema is that of
// the program.
func (p *spParser) packageNamed(name string) *spPackage { return p.packageIn(p.s.schema, name) }

func (p *spParser) packageIn(schema, name string) *spPackage {
	if q := p.prog.pack; q != nil && strings.EqualFold(q.name, schema+"."+name) {
		return q
	}
	c, err := p.s.current()
	if err != nil {
		p.fail(err)
	}
	q, err := p.s.packageOf(c, schema, name)
	if err != nil {
		p.fail(err)
	}
	if q != nil {
		for _, a := range q.types.anchors {
			if a.table == nil && !p.creating {
				p.fail(mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, a.schema, a.name))
			}
		}
		p.prog.anchors = append(p.prog.anchors, q.types.anchors...)
	}
	return q
}

// packageOf returns a parsed package, or nil if there is none of that name.
func (s *Session) packageOf(c *store.Catalog, schema, name string) (*spPackage, error) {
	spec, body := c.Routine(schema, packageSpec, name), c.Routine(schema, packageBody, name)
	if spec == nil {
		return nil, nil
	}
	key := schema + "." + strings.ToLower(name)
	same := func(a, b *store.Routine) bool { return a == b || a != nil && b != nil && reflect.DeepEqual(a, b) }
	if q := s.packages[key]; q != nil && same(q.spec, spec) && same(q.body, body) && (q.prog == nil || !s.moved(q.prog)) && !s.moved(q.types.spProgram) {
		return q, nil
	}
	q := &spPackage{name: spec.Schema + "." + spec.Name, spec: spec, body: body}
	if s.nested++; s.nested > 1000 { // types of packages that need each other, created by two servers at once
		s.nested--
		return nil, mysql.NewError(1436, "Thread stack overrun: the packages that "+name+" needs are nested too deeply")
	}
	defer func() { s.nested-- }()
	err := s.under(schema, spec.Mode, func() error {
		p := newSpParser(s, spec.Body)
		if p.parse(func() { p.specification(q) }) == nil {
			return nil
		}
		p = newSpParser(s, spec.Body)
		p.creating = true // a table is missing, which only those need that use the type
		return p.parse(func() { p.specification(q) })
	})
	if err == nil && body != nil {
		if s.packages == nil {
			s.packages = map[string]*spPackage{}
		}
		s.packages[key] = &spPackage{name: q.name, spec: spec, body: body, types: q.types} // for the types while the body is parsed
		err = s.under(schema, body.Mode, func() error {
			p := newSpParser(s, body.Body)
			return p.parse(func() { p.packageBody(q) })
		})
		delete(s.packages, key)
	}
	if err != nil {
		return nil, err
	}
	if s.packages == nil {
		s.packages = map[string]*spPackage{}
	}
	s.packages[key] = q
	return q, nil
}

// specification reads what follows the name and characteristics in CREATE PACKAGE.
func (p *spParser) specification(q *spPackage) {
	p.prog = &spProgram{name: q.name, kind: packageSpec}
	p.push()
	q.types, q.subs = p.names, map[string]*spSub{}
	if p.oracle() && !p.accept("IS") {
		p.expect("AS")
	}
	for !p.peek().is("END") {
		switch {
		case p.peek().is("TYPE") && p.at(2).is("IS"):
			p.typeDefinition()
		case p.accept("DECLARE"):
			if !p.peek().is("TYPE") {
				p.i--
				p.syntax()
			}
			p.typeDefinition()
		case p.peek().isOne(store.Procedure, store.Function):
			sub := p.subHeader(q)
			key := store.RoutineKey(sub.prog.kind, sub.name)
			if slices.Contains(q.public, key) {
				p.fail(mysql.NewDefaultError(mysql.ER_SP_ALREADY_EXISTS, sub.prog.kind, q.short()+"."+sub.name))
			}
			q.public, q.signatures = append(q.public, key), append(q.signatures, sub.signature())
		default:
			p.syntax()
		}
		p.expect(";")
	}
	p.endPackage(q)
}

func (q *spPackage) short() string { return q.name[strings.IndexByte(q.name, '.')+1:] }

func (p *spParser) endPackage(q *spPackage) {
	p.expect("END")
	if t := p.peek(); t.kind == 'w' || t.kind == 'q' {
		if !strings.EqualFold(t.name(), q.short()) {
			p.failWith(4083, "END identifier '"+t.name()+"' does not match '"+q.short()+"'")
		}
		p.i++
	}
}

// subHeader reads a routine of a package up to its body.
func (p *spParser) subHeader(q *spPackage) *spSub {
	sub := &spSub{pack: q, from: p, at: p.i}
	kind := strings.ToUpper(p.next().text)
	sub.name = p.shortName()
	if sub.name == "" || strings.HasSuffix(sub.name, " ") || strings.Contains(sub.name, ".") {
		p.failWith(1458, "Incorrect routine name '"+sub.name+"'")
	}
	sub.prog = &spProgram{name: q.name + "." + sub.name, kind: kind, pack: q}
	own := *p
	own.prog, own.names, own.returned = sub.prog, cmp.Or(q.scope, q.types), false
	own.places, own.marks, own.gotos = nil, nil, nil
	own.push()
	if own.peek().text == "(" {
		own.parameters()
	} else if !p.oracle() {
		own.syntax()
	}
	if kind == store.Function {
		if p.oracle() {
			own.expect("RETURN")
		} else {
			own.expect("RETURNS")
		}
		own.result(sub.name)
	}
	sub.def = &store.Routine{Schema: q.spec.Schema, Kind: kind, Name: q.short() + "." + sub.name, Access: "CONTAINS SQL"}
	given := characteristics{Routine: *sub.def}
	if own.characteristics(&given); given.Language != "" || given.Libraries != nil {
		own.syntax()
	}
	sub.def = &given.Routine
	if q.body != nil {
		sub.def.Mode, sub.def.Definer, sub.def.Security = q.body.Mode, q.body.Definer, q.body.Security
	}
	if t := own.peek(); t.text != ";" && p.prog.kind == packageBody {
		own.prog.body = own.subBody()
	} else {
		sub.forward = true
	}
	p.i = own.i
	return sub
}

func (p *spParser) subBody() spNode {
	p.body()
	return p.prog.body
}

// packageBody reads what follows the name and characteristics in CREATE PACKAGE BODY.
func (p *spParser) packageBody(q *spPackage) {
	p.prog = &spProgram{name: q.name, kind: packageBody, pack: q}
	p.names = q.types
	p.push()
	p.names.label = &spLabel{}
	q.prog, q.scope, q.subs = p.prog, p.names, map[string]*spSub{}
	b := &spBlock{label: p.names.label}
	if p.oracle() {
		if !p.accept("IS") {
			p.expect("AS")
		}
		p.names.conds, p.names.cursors = map[string]*spCondition{}, map[string]*spCursor{}
		p.declarations(b)
	} else {
		p.declares(b)
		if len(b.cursors)+len(b.handlers) > 0 {
			p.syntax()
		}
	}
	for p.peek().isOne(store.Procedure, store.Function) {
		sub := p.subHeader(q)
		key := store.RoutineKey(sub.prog.kind, sub.name)
		if old := q.subs[key]; old != nil && (!old.forward || sub.forward) {
			p.fail(mysql.NewDefaultError(mysql.ER_SP_ALREADY_EXISTS, sub.prog.kind, q.short()+"."+sub.name))
		}
		q.subs[key] = sub
		p.expect(";")
	}
	if !p.oracle() {
		b.body = p.list("END")
	} else if p.accept("BEGIN") {
		b.body = p.list("END", "EXCEPTION")
		if p.accept("EXCEPTION") {
			p.exceptions(b)
		}
	}
	p.endPackage(q)
	p.resolve()
	p.prog.body = b
	for i, key := range q.public {
		if q.subs[key] == nil || q.subs[key].signature() != q.signatures[i] {
			kind, name, _ := strings.Cut(key, " ")
			p.failWith(4095, kind+" `"+q.name+"."+name+"` is declared in the package specification but is not defined in the package body")
		}
	}
	for _, sub := range q.subs {
		if sub.forward {
			p.failWith(4096, sub.prog.kind+" `"+q.name+"."+sub.name+"` has a forward declaration but is not defined")
		}
	}
}

// begin runs the statements of a package before it is used for the first time. x is
// the statement that calls one of its functions, if it is one.
func (q *spPackage) begin(s *Session, x *execution) (err error) {
	if q.ready {
		return nil
	}
	q.ready = true
	q.frame = &spFrame{spProgram: q.prog}
	q.frame.start()
	defer func() {
		if err != nil {
			q.ready = false
		}
	}()
	if x != nil {
		s.undo(func() { q.ready = false })
		_, err = x.program(q.frame, q.body.Schema, q.body.Mode, definerOf(q.body))
		return err
	}
	leave, err := s.within(q.frame, q.body.Schema, q.body.Mode, definerOf(q.body))
	if err != nil {
		return err
	}
	_, err = (&spRun{s, q.frame}).exec(q.prog.body)
	leave()
	return bare(err)
}

// spCallee is a routine that a statement calls.
type spCallee struct {
	def  *store.Routine
	prog *spProgram
	sub  *spSub // if it is in a package
}

// another returns a copy of the program with statements of its own, for recursion.
func (c spCallee) another(s *Session) (p *spProgram, err error) {
	if c.sub == nil {
		before := s.programs[c.def]
		delete(s.programs, any(c.def))
		p, err = s.routine(c.def)
		s.programs[c.def] = before
		return p, err
	}
	q := c.sub.pack
	err = s.under(q.body.Schema, q.body.Mode, func() error {
		own := *c.sub.from
		own.i = c.sub.at
		return own.parse(func() { p = own.subHeader(q).prog })
	})
	return p, err
}

// findRoutine looks up a routine and checks that it may be called. A procedure must
// exist; for a function of an unknown name without a schema the result is nil.
func (s *Session) findRoutine(c *store.Catalog, a *rights, kind, schema, name string) (*spCallee, error) {
	inside := (*spPackage)(nil)
	if s.names != nil {
		inside = s.names.pack
	}
	key := store.RoutineKey(kind, name)
	if schema == "" && inside != nil {
		if sub := inside.subs[key]; sub != nil {
			return &spCallee{sub.def, sub.prog, sub}, nil
		}
	}
	db, pack := apart(schema)
	if pack == "" && schema != "" && c.Routine(s.schema, packageSpec, schema) != nil {
		db, pack = s.schema, schema
	}
	if pack != "" {
		full := db + "." + pack
		if inside != nil && strings.EqualFold(inside.name, full) {
			if sub := inside.subs[key]; sub != nil {
				return &spCallee{sub.def, sub.prog, sub}, nil
			}
		}
		spec := c.Routine(db, packageSpec, pack)
		unknown := mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, kind, full+"."+name)
		if a != nil && !a.all && a.routine(db, packageSpec, pack)|a.routine(db, packageBody, pack) == 0 {
			return nil, a.needRoutine(store.Execute, db, packageBody, pack)
		}
		if spec == nil {
			return nil, unknown
		}
		q, err := s.packageOf(c, db, pack)
		if err != nil {
			return nil, err
		}
		if !slices.Contains(q.public, key) {
			return nil, mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, kind, pack+"."+name)
		}
		if q.body == nil {
			return nil, unknown
		}
		if a != nil {
			if err := a.needRoutine(store.Execute, db, packageBody, pack); err != nil {
				return nil, err
			}
		}
		sub := q.subs[key]
		return &spCallee{sub.def, sub.prog, sub}, nil
	}
	schema = cmp.Or(schema, s.schema)
	def := c.Routine(schema, kind, name)
	optional := kind == store.Function && db == ""
	if a != nil && (def != nil || !optional) {
		if err := a.needRoutine(store.Execute, schema, kind, name); err != nil {
			return nil, err
		}
	}
	if def == nil {
		if optional {
			return nil, nil
		}
		return nil, mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, kind, schema+"."+name)
	}
	p, err := s.routine(def)
	if err != nil {
		return nil, err
	}
	return &spCallee{def, p, nil}, nil
}

// createPackage reads the rest of CREATE PACKAGE [BODY].
func (p *spParser) createPackage(kind, definer string, quiet bool) *custom {
	schema, name := p.qualified()
	p.longName(name)
	def := store.Routine{Schema: schema, Kind: kind, Name: name, Definer: definer, Collation: p.s.collation, Security: "DEFINER", Access: "CONTAINS SQL"}
	given := characteristics{Routine: def}
	p.characteristics(&given)
	if def = given.Routine; def.Language != "" || def.Libraries != nil || def.Deterministic || def.Access != "CONTAINS SQL" {
		p.syntax()
	}
	start := p.peek().at
	q := &spPackage{name: schema + "." + name, spec: &def}
	c, err := p.s.current()
	if err != nil {
		p.fail(err)
	}
	p.creating = true
	exists := mysql.NewDefaultError(mysql.ER_SP_ALREADY_EXISTS, kind, name)
	if kind == packageBody {
		spec := c.Routine(schema, packageSpec, name)
		if spec == nil {
			p.fail(mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, packageSpec, schema+"."+name))
		}
		known, err := p.s.specOf(spec)
		if err != nil {
			p.fail(err)
		}
		q.spec, q.types, q.public, q.signatures = spec, known.types, known.public, known.signatures
		p.packageBody(q)
	} else {
		p.specification(q)
	}
	p.end()
	def.Body = strings.TrimRight(p.text[start:p.peek().at], " \t\r\n")
	st := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		a, err := s.rights()
		if err == nil {
			err = cmp.Or(a.needSchema(store.CreateRoutine, schema), s.mayDefine(definer))
		}
		if err != nil {
			return nil, err
		}
		def.Mode = s.modeText()
		def.Created = s.now().UTC().Truncate(time.Second)
		def.Altered = def.Created
		err = s.db.PutRoutine(def, false, s.replacing, s.acting.name)
		switch {
		case errors.Is(err, store.ErrRoutineExists):
			if !quiet {
				return nil, exists
			}
			s.note("Note", exists.Code, exists.Message)
		case err != nil:
			return nil, ddlError(err, schema, name)
		}
		return ok(0, 0), nil
	})
	st.kind, st.create, st.ddl = kind, true, true
	return st
}

// specOf parses the specification of a package.
func (s *Session) specOf(spec *store.Routine) (*spPackage, error) {
	q := &spPackage{name: spec.Schema + "." + spec.Name, spec: spec}
	return q, s.under(spec.Schema, spec.Mode, func() error {
		p := newSpParser(s, spec.Body)
		p.creating = true
		return p.parse(func() { p.specification(q) })
	})
}

// packageKind reads PACKAGE [BODY].
func (p *spParser) packageKind() string {
	switch {
	case p.accept(packageSpec, "BODY"):
		return packageBody
	case p.accept(packageSpec):
		return packageSpec
	}
	return ""
}
