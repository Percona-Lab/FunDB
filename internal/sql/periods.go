package sql

import (
	"cmp"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Application-time periods of MariaDB: two columns that say from when until when a row is
// true. See versioning.go for how the clauses get through the parser.

// Errors of MariaDB.
const (
	erPeriodTemporary = 4152
	erPeriodTypes     = 4153
	erPeriodTwice     = 4154
	erPeriodGenerated = 4155
	erPeriodNotFound  = 4156
	erPeriodUpdated   = 4157
	erPeriodDrop      = 4158
	erPeriodInKey     = 4170
	erPeriodKeyKind   = 4171
)

// periodDesign is store.Period while the definition is being put together.
type periodDesign struct {
	name       string
	start, end *store.Column
	check      *store.Check
}

// setPeriods adds the periods of a statement to the definition. That for SYSTEM_TIME goes to v.
func (d *design) setPeriods(list []*ast.Constraint, v *versioningOf) error {
	for _, k := range list {
		name, start, end, optional := periodOf(k)
		if strings.EqualFold(name, "SYSTEM_TIME") {
			if v.period {
				return syntaxError("a second PERIOD FOR SYSTEM_TIME")
			}
			v.period, v.start, v.end = true, start, end
			continue
		}
		if name == "" || strings.HasSuffix(name, " ") {
			return mysql.NewDefaultError(mysql.ER_WRONG_COLUMN_NAME, name)
		}
		if d.period != nil {
			if optional {
				continue
			}
			return mysql.NewError(erPeriodTwice, "Cannot specify more than one application-time period")
		}
		if d.find(name) != nil {
			return mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, name)
		}
		p := &periodDesign{name: name, start: d.find(start), end: d.find(end)}
		if strings.EqualFold(start, end) {
			return mysql.NewDefaultError(mysql.ER_FIELD_SPECIFIED_TWICE, start)
		}
		for i, c := range []*store.Column{p.start, p.end} {
			if c == nil {
				return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, []string{start, end}[i], name)
			}
			if !c.Type.IsTime() || c.Type == store.YearType || c.RowTime != "" {
				return mysql.NewDefaultError(mysql.ER_WRONG_FIELD_SPEC, c.Name)
			}
			if c.Generated != "" {
				return mysql.NewError(erPeriodGenerated, "Period field `"+c.Name+"` cannot be GENERATED ALWAYS AS")
			}
		}
		if p.start.Type != p.end.Type || p.start.Scale != p.end.Scale {
			return mysql.NewError(erPeriodTypes, "Fields of PERIOD FOR `"+name+"` have different types")
		}
		p.start.NotNull, p.end.NotNull = true, true
		p.check = &store.Check{Expr: "`" + strings.ReplaceAll(p.start.Name, "`", "``") + "`<`" + strings.ReplaceAll(p.end.Name, "`", "``") + "`", Period: true}
		d.period = p
	}
	return nil
}

// addPeriodCheck adds the constraint that a period begins before it ends. It has the name
// of the period unless another one has it.
func (d *design) addPeriodCheck() {
	p := d.period
	if p == nil {
		return
	}
	p.check.Name = p.name
	for i := 1; d.hasCheck(p.check.Name); i++ {
		suffix, name := "_"+itoa(i), []rune(p.name)
		p.check.Name = string(name[:min(len(name), 64-len(suffix))]) + suffix
	}
	if !slices.Contains(d.checks, p.check) {
		d.checks = append(d.checks, p.check)
	}
}

func periodNotFound(name string) error {
	return mysql.NewError(erPeriodNotFound, "Period `"+name+"` is not found in table")
}

// dropPeriod removes the period with this name.
func (a *alteration) dropPeriod(name string) error {
	p := a.period
	if p == nil || !strings.EqualFold(p.name, name) {
		return mysql.NewError(mysql.ER_CANT_DROP_FIELD_OR_KEY, "Can't DROP PERIOD `"+name+"`; check that it exists")
	}
	if a.keyPeriod || slices.ContainsFunc(a.indexes, func(ix *indexDesign) bool { return ix.Period }) {
		return periodNotFound(p.name)
	}
	a.checks = slices.DeleteFunc(a.checks, func(k *store.Check) bool { return k == p.check })
	a.period = nil
	return nil
}

// periodParts replaces "p WITHOUT OVERLAPS" at the end of a key by the columns of the
// period p.
func (d *design) periodParts(parts []keyPart, index string) (out []keyPart, own bool, err error) {
	at := slices.IndexFunc(parts, func(p keyPart) bool { return strings.HasPrefix(p.name, versionMark) })
	if at < 0 {
		return parts, false, nil
	}
	if at != len(parts)-1 || at == 0 {
		return nil, false, syntaxError("WITHOUT OVERLAPS")
	}
	name := strings.TrimPrefix(parts[at].name, versionMark)
	p := d.period
	if p == nil || !strings.EqualFold(p.name, name) {
		return nil, false, periodNotFound(name)
	}
	for _, k := range parts[:at] {
		if c := d.find(k.name); c != nil && (c.Type == store.Text) && k.length == 0 {
			return nil, false, mysql.NewError(erPeriodKeyKind, "Key `"+cmp.Or(index, parts[0].name)+"` cannot have WITHOUT OVERLAPS")
		}
		if strings.EqualFold(k.name, p.start.Name) || strings.EqualFold(k.name, p.end.Name) {
			return nil, false, mysql.NewError(erPeriodInKey, "Key `"+cmp.Or(index, parts[0].name)+"` cannot explicitly include column `"+k.name+"`")
		}
	}
	return append(slices.Clone(parts[:at]), keyPart{name: p.end.Name}, keyPart{name: p.start.Name}), true, nil
}

// withoutRowEnd removes the column with the end of versions from a key: that of current
// rows is always the same. Statements of MariaDB name it.
func (d *design) withoutRowEnd(parts []keyPart) []keyPart {
	if d.versioning == nil || len(parts) < 2 {
		return parts
	}
	if c := d.find(parts[len(parts)-1].name); c != nil && c.RowTime == store.RowEnd && !c.Implicit {
		return parts[:len(parts)-1]
	}
	return parts
}

// dropPeriodOf is DROP PERIOD [IF EXISTS] FOR.
func (a *alteration) dropPeriodOf(k *ast.Constraint) error {
	name, _, _, optional := periodOf(k)
	if strings.EqualFold(name, "SYSTEM_TIME") {
		if a.versioning != nil && !a.versioning.Implicit {
			start, end := a.old.RowTimes()
			return mysql.NewError(erVersMissing, "Wrong parameters for `"+a.old.Name+"`: missing 'DROP COLUMN `"+a.old.Columns[start].Name+"`, DROP COLUMN `"+a.old.Columns[end].Name+"`'")
		}
		if a.versioning != nil || a.old.Versioning != nil && a.old.Versioning.Implicit {
			return mysql.NewError(mysql.ER_CANT_DROP_FIELD_OR_KEY, "Can't DROP PERIOD FOR SYSTEM_TIME on `"+a.old.Name+"`; check that it exists")
		}
		return nil
	}
	err := a.dropPeriod(name)
	if err != nil && optional {
		a.notes = append(a.notes, err)
		return nil
	}
	return err
}

// periodInformation returns the columns and rows of the tables of information_schema about
// periods.
func periodInformation(s *Session, name string, c *store.Catalog, catalog string) (columns string, periods []store.Row) {
	var keys []store.Row
	for _, t := range s.tablesShown(c) {
		if start, end := t.RowTimes(); start >= 0 && !t.Columns[start].Implicit {
			periods = append(periods, listed(catalog, t.Schema, t.Name, "SYSTEM_TIME", t.Columns[start].Name, t.Columns[end].Name))
		}
		p := t.Period
		if p == nil {
			continue
		}
		periods = append(periods, listed(catalog, t.Schema, t.Name, p.Name, t.Columns[p.Start].Name, t.Columns[p.End].Name))
		key := func(index string) {
			keys = append(keys, listed(catalog, t.Schema, index, catalog, t.Schema, t.Name, p.Name))
		}
		if t.KeyPeriod {
			key("PRIMARY")
		}
		for _, ix := range t.Indexes {
			if ix.Period {
				key(ix.Name)
			}
		}
	}
	if name == "PERIODS" {
		return "TABLE_CATALOG TABLE_SCHEMA TABLE_NAME PERIOD START_COLUMN_NAME END_COLUMN_NAME", periods
	}
	return "CONSTRAINT_CATALOG CONSTRAINT_SCHEMA CONSTRAINT_NAME TABLE_CATALOG TABLE_SCHEMA TABLE_NAME PERIOD_NAME", keys
}
