package sql

import (
	"cmp"
	"errors"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has what ALTER TABLE does with partitions. Those that stay keep their keys,
// and new ones begin without: so adding, dropping and emptying a partition is a change of
// the definition. Only rows of partitions that are divided anew are written again, in the
// same way as ALTER TABLE does it for a table that is in use.

// changesPartitions reports whether a part of ALTER TABLE changes single partitions. It
// stands alone in a statement.
func changesPartitions(spec *ast.AlterTableSpec) bool {
	switch spec.Tp {
	case ast.AlterTableAddPartitions, ast.AlterTableDropPartition, ast.AlterTableTruncatePartition,
		ast.AlterTableCoalescePartitions, ast.AlterTableReorganizePartition, ast.AlterTableRebuildPartition:
		return true
	}
	return false
}

// upkeep returns what a part of ALTER TABLE has in common with ANALYZE TABLE and the like.
func upkeep(spec *ast.AlterTableSpec) string {
	switch spec.Tp {
	case ast.AlterTableCheckPartitions:
		return "check"
	case ast.AlterTableOptimizePartition:
		return "optimize"
	case ast.AlterTableRepairPartition:
		return "repair"
	}
	return ""
}

func namesOf(list []ast.CIStr) (out []string) {
	for _, n := range list {
		out = append(out, n.O)
	}
	return out
}

// partition applies a part of ALTER TABLE that is about partitions.
func (a *alteration) partition(spec *ast.AlterTableSpec) error {
	s := a.session
	if spec.Tp == ast.AlterTablePartition {
		var err error
		if a.old.Temporary {
			return s.temporaryPartitions()
		}
		if len(a.catalog.Children(a.old.Schema, a.old.Name)) > 0 || len(a.old.ForeignKeys) > 0 {
			if s.maria() {
				return mysql.NewDefaultError(mysql.ER_ROW_IS_REFERENCED)
			}
			return a.foreignPartitions()
		}
		if a.partitioning, err = s.partitioned(spec.Partition, a.design, "innodb", a.text); err == nil {
			a.rewrite = true
		}
		return err
	}
	if a.old.Partitioning == nil {
		return errNotPartitioned()
	}
	if spec.Tp == ast.AlterTableRemovePartitioning {
		a.partitioning, a.rewrite = nil, true
		return nil
	}
	p := a.old.Partitioning.Copy()
	a.partitioning, a.partly = p, true
	names := namesOf(spec.PartitionNames)
	// The partitions that the statement names. MySQL wants to have them in any order, but
	// each one only once.
	var chosen []int
	find := func(verb string) error {
		for _, n := range names {
			i := slices.IndexFunc(p.Parts, func(x *store.Partition) bool { return strings.EqualFold(x.Name, n) })
			if i < 0 || slices.Contains(chosen, i) {
				return errPartitionList(verb)
			}
			chosen = append(chosen, i)
		}
		slices.Sort(chosen)
		return nil
	}
	list := strings.Join(quotedNames(names), ", ")
	hashed := p.By.Method == store.ByHash || p.By.Method == store.ByKey
	each := max(len(p.Parts[0].Sub), 1)
	switch spec.Tp {
	case ast.AlterTableAddPartitions:
		return a.addPartitions(spec, p, each)
	case ast.AlterTableDropPartition:
		if hashed {
			return mysql.NewError(1512, "DROP PARTITION can only be used on RANGE/LIST partitions")
		}
		if len(names) >= len(p.Parts) {
			return mysql.NewError(1508, "Cannot remove all partitions, use DROP TABLE instead")
		}
		if err := find("DROP"); err != nil {
			return err
		}
		p.Parts = slices.DeleteFunc(p.Parts, func(x *store.Partition) bool {
			return slices.ContainsFunc(names, func(n string) bool { return strings.EqualFold(x.Name, n) })
		})
		a.clause = "DROP PARTITION " + list
		return s.loggable(a.old)
	case ast.AlterTableTruncatePartition:
		leaves := p.Leaves()
		for _, n := range names {
			which := a.old.PartsNamed(n)
			if which != nil && s.maria() && !slices.ContainsFunc(p.Parts, func(x *store.Partition) bool { return strings.EqualFold(x.Name, n) }) {
				return mysql.NewError(1567, "Incorrect partition name")
			}
			if which == nil {
				return errUnknownPartition(n, a.old.Name)
			}
			for _, i := range which {
				emptied(leaves[i])
			}
		}
		a.clause = "TRUNCATE PARTITION " + list
		return s.loggable(a.old)
	case ast.AlterTableCoalescePartitions:
		n := int(min(spec.Num, 1<<20))
		switch {
		case !hashed:
			return mysql.NewError(1509, "COALESCE PARTITION can only be used on HASH/KEY partitions")
		case n == 0:
			return mysql.NewError(1515, "At least one partition must be coalesced")
		case n >= len(p.Parts):
			return mysql.NewError(1508, "Cannot remove all partitions, use DROP TABLE instead")
		}
		p.Parts, p.By.Counted, a.rewrite = p.Parts[:len(p.Parts)-n], true, true
		p.Anew()
		a.clause = "COALESCE PARTITION " + itoa(n)
	case ast.AlterTableRebuildPartition:
		if spec.OnAllPartitions {
			p.Anew()
			a.clause = "REBUILD PARTITION ALL"
		} else {
			if err := find("REBUILD"); err != nil {
				return err
			}
			for _, i := range chosen {
				renewed(p.Parts[i])
			}
			a.clause = "REBUILD PARTITION " + list
		}
		a.rewrite = true
	case ast.AlterTableReorganizePartition:
		if len(names) > len(p.Parts) {
			return mysql.NewError(1516, "More partitions to reorganize than there are partitions")
		}
		if len(spec.PartDefinitions) == 0 {
			if !hashed {
				return mysql.NewError(1511, "REORGANIZE PARTITION without parameters can only be used on auto-partitioned tables using HASH PARTITIONs")
			}
			a.partitioning, a.partly = a.old.Partitioning, false
			return nil
		}
		if err := a.kindOfValues(spec.PartDefinitions, p.By.Method); err != nil {
			return err
		}
		if hashed && len(spec.PartDefinitions) != len(names) {
			return mysql.NewError(1510, "REORGANIZE PARTITION can only be used to reorganize partitions not to change their numbers")
		}
		if err := find("REORGANIZE"); err != nil {
			return err
		}
		return a.reorganize(spec, p, chosen, list)
	}
	return nil
}

func quotedNames(names []string) (out []string) {
	for _, n := range names {
		out = append(out, quoteName(n))
	}
	return out
}

// emptied has a part begin with new keys, and renewed all parts of a partition.
func emptied(x *store.Partition) { x.ID, x.Layout, x.Unchecked = 0, nil, false }

func renewed(x *store.Partition) {
	if len(x.Sub) == 0 {
		emptied(x)
	}
	for _, sub := range x.Sub {
		emptied(sub)
	}
}

func errUnknownPartition(name, table string) error {
	return mysql.NewError(1735, "Unknown partition '"+name+"' in table '"+table+"'")
}

// kindOfValues returns an error for definitions of partitions that do not suit the method
// of the table.
func (a *alteration) kindOfValues(list []*ast.PartitionDefinition, method string) error {
	for _, x := range list {
		other := ""
		switch x.Clause.(type) {
		case *ast.PartitionDefinitionClauseLessThan:
			if method != store.ByRange {
				other = "RANGE PARTITIONING can use VALUES LESS THAN"
			}
		case *ast.PartitionDefinitionClauseIn:
			if method != store.ByList {
				other = "LIST PARTITIONING can use VALUES IN"
			}
		case *ast.PartitionDefinitionClauseNone:
			if method == store.ByRange {
				return mysql.NewError(1479, "Syntax error: RANGE PARTITIONING requires definition of VALUES LESS THAN for each partition")
			} else if method == store.ByList {
				return mysql.NewError(1479, "Syntax error: LIST PARTITIONING requires definition of VALUES IN for each partition")
			}
		}
		if other != "" {
			return mysql.NewError(1480, "Only "+other+" in partition definition")
		}
	}
	return nil
}

func (a *alteration) addPartitions(spec *ast.AlterTableSpec, p *store.Partitioning, each int) error {
	s, method := a.session, p.By.Method
	n := int(min(spec.Num, 1<<20))
	if len(spec.PartDefinitions) > 0 {
		n = len(spec.PartDefinitions)
	}
	if method == store.ByRange || method == store.ByList {
		if len(spec.PartDefinitions) == 0 {
			return mysql.NewError(1492, "For "+method+" partitions each partition must be defined")
		}
	} else if n == 0 {
		return mysql.NewError(1514, "At least one partition must be added")
	}
	if (len(p.Parts)+n)*each > store.MaxPartitions {
		return errManyPartitions()
	}
	if err := a.kindOfValues(spec.PartDefinitions, method); err != nil {
		return err
	}
	var added []*store.Partition
	if len(spec.PartDefinitions) == 0 {
		added = numberedPart(len(p.Parts), n)
		a.clause = "ADD PARTITION PARTITIONS " + itoa(n)
	} else {
		subs := 0
		if p.Sub != nil {
			subs = each
		}
		var err error
		if added, err = s.partitions(spec.PartDefinitions, p, a.design, subs, mysql.NewError(1513, "Trying to Add partition(s) with wrong number of subpartitions")); err != nil {
			return err
		}
		if err := checkEngines(spec.PartDefinitions, "innodb", s.maria()); err != nil {
			return err
		}
	}
	if method == store.ByHash || method == store.ByKey {
		p.Anew()
		a.rewrite, p.By.Counted, p.By.Named = true, true, p.By.Named || len(spec.PartDefinitions) > 0
	} else if method == store.ByList {
		// Rows of the DEFAULT partition may belong to the new ones.
		a.renewRest(p)
	}
	p.Parts = append(p.Parts, added...)
	if a.clause == "" {
		a.clause = "ADD PARTITION " + s.inMySQL().partitionDefinitions(added, p)
	}
	return checkPartitionNames(p)
}

func (a *alteration) renewRest(p *store.Partitioning) {
	for _, x := range p.Parts {
		if x.Rest {
			renewed(x)
			a.rewrite = true
		}
	}
}

func (a *alteration) reorganize(spec *ast.AlterTableSpec, p *store.Partitioning, chosen []int, list string) error {
	s, method := a.session, p.By.Method
	first, last := chosen[0], chosen[len(chosen)-1]
	if last-first+1 != len(chosen) && method != store.ByHash && method != store.ByKey {
		return mysql.NewError(1519, "When reorganizing a set of partitions they must be in consecutive order")
	}
	n := len(spec.PartDefinitions)
	subs := len(p.Parts[0].Sub)
	if (len(p.Parts)-len(chosen)+n)*max(subs, 1) > store.MaxPartitions {
		return errManyPartitions()
	}
	added, err := s.partitions(spec.PartDefinitions, p, a.design, subs, mysql.NewError(1485, wrongSubpartitions))
	if err != nil {
		return err
	}
	if err := checkEngines(spec.PartDefinitions, "innodb", s.maria()); err != nil {
		return err
	}
	a.clause = "REORGANIZE PARTITION " + list + " INTO " + s.inMySQL().partitionDefinitions(added, p)
	if method == store.ByHash || method == store.ByKey { // only the names and options change
		for i, x := range added {
			old := p.Parts[chosen[i]]
			x.ID, x.Layout, x.Unchecked = old.ID, old.Layout, old.Unchecked
			p.Parts[chosen[i]] = x
		}
		p.By.Named = true
		return checkPartitionNames(p)
	}
	a.rewrite = true
	a.renewRest(p)
	a.last = &[2]int{last, first + n - 1}
	a.open = last == len(p.Parts)-1
	p.Parts = slices.Replace(p.Parts, first, last+1, added...)
	return checkPartitionNames(p)
}

// sameEnd checks that REORGANIZE PARTITION does not change the range of the partitions as
// a whole, except at the end.
func (a *alteration) sameEnd(def *store.Table) error {
	if a.last == nil || def.Partitioning.By.Method != store.ByRange {
		return nil
	}
	if same, further := a.old.SameLimit(def, a.last[0], a.last[1]); !same && !(further && a.open) {
		return mysql.NewError(1520, "Reorganize of range partitions cannot change total ranges except for last partition where it can extend the range")
	}
	return nil
}

// moved returns what divides rows anew without changing them.
func (a *alteration) moved(def *store.Table) func(store.Row) (store.Row, error) {
	fresh := map[int]bool{}
	for i, x := range def.Partitioning.Leaves() {
		fresh[i] = x.ID == 0
	}
	return func(row store.Row) (store.Row, error) {
		i, err := def.Locate(row)
		var none *store.NoPartitionError
		if errors.As(err, &none) {
			return nil, nil // as in MySQL
		}
		if err == nil && !fresh[i] {
			text := ""
			for j, c := range def.Columns {
				if !c.Hidden {
					text += " " + c.Name + ":" + row[j].String()
				}
			}
			err = mysql.NewError(1863, "Found a row in wrong partition from REBUILD/REORGANIZED partition: "+itoa(i)+
				" to non included partition (new definition): "+itoa(i)+text)
		}
		return row, err
	}
}

// partitionChange is finish for changes of single partitions.
func (a *alteration) partitionChange() (*store.Change, error) {
	def, err := a.table()
	if err != nil {
		return nil, err
	}
	if err := a.sameEnd(def); err != nil {
		return nil, err
	}
	def.ID, def.Created = a.old.ID, a.old.Created
	ch := &store.Change{Def: def, Clause: a.clause}
	if a.rewrite {
		ch.Convert = a.moved(def)
	}
	return ch, nil
}

// needsPartitions returns the error for a column that decides about partitions.
func (a *alteration) needsPartitions(c *store.Column) error {
	if a.partitioning != nil && a.session.maria() { // where they are renamed, see renamePartitioning
		return nil
	}
	if a.partitioning != nil && slices.Contains(partitionColumns(a.partitioning), strings.ToLower(c.Name)) {
		return mysql.NewError(3855, "Column '"+c.Name+"' has a partitioning function dependency and cannot be dropped or renamed.")
	}
	return nil
}

// renamePartitioning has partitions go by the new name of a column.
func (a *alteration) renamePartitioning(from, to string) {
	if a.partitioning == nil {
		return
	}
	p := a.partitioning.Copy()
	for _, by := range []*store.Division{&p.By, p.Sub} {
		if by == nil {
			continue
		}
		if by.Expr != "" {
			by.Expr = renamedIn(by.Expr, from, to)
		}
		for _, list := range []*[]string{&by.Columns, &by.Chosen} {
			*list = slices.Clone(*list)
			for i, n := range *list {
				if strings.EqualFold(n, from) {
					(*list)[i] = to
				}
			}
		}
	}
	a.partitioning = p
}

// divides reports whether rows may belong elsewhere if the type of a column changes. The
// numbers of KEY depend on how a value is stored.
func (a *alteration) divides(from, to *store.Column) bool {
	return a.partitioning != nil && slices.Contains(partitionColumns(a.partitioning), strings.ToLower(from.Name)) &&
		(from.Type != to.Type || from.Length != to.Length || from.Scale != to.Scale || from.Unsigned != to.Unsigned ||
			from.Binary != to.Binary || from.Collation != to.Collation || from.NotNull != to.NotNull)
}

// partitionStatement runs those forms of ALTER TABLE on partitions that do not define
// anything new.
func (s *Session) partitionStatement(x *ast.AlterTableStmt, binary bool) (r *mysql.Result, done bool, err error) {
	if len(x.Specs) != 1 {
		if i := slices.IndexFunc(x.Specs, func(o *ast.AlterTableSpec) bool {
			return changesPartitions(o) || upkeep(o) != "" || o.Tp == ast.AlterTableExchangePartition
		}); i >= 0 {
			only := *x
			only.Specs = x.Specs[i : i+1]
			own := slices.ContainsFunc(x.Specs, func(o *ast.AlterTableSpec) bool {
				return o != x.Specs[i] && o.Tp != ast.AlterTableLock && o.Tp != ast.AlterTableAlgorithm
			})
			if own {
				return nil, true, mysql.NewError(mysql.ER_PARSE_ERROR, "You have an error in your SQL syntax; changes of partitions cannot be combined with others")
			}
			return s.partitionStatement(&only, binary)
		}
		return nil, false, nil
	}
	spec := x.Specs[0]
	if done, err := s.convertPartition(x.Table, spec); done {
		return ok(0, 0), true, err
	}
	if what := upkeep(spec); what != "" {
		r, err = s.partitionUpkeep(x.Table, what, namesOf(spec.PartitionNames), binary)
		return r, true, err
	}
	switch spec.Tp {
	case ast.AlterTableExchangePartition:
		return ok(0, 0), true, s.exchangePartition(x.Table, spec.PartitionNames[0].O, spec.NewTable, spec.WithValidation)
	case ast.AlterTableTruncatePartition:
		if !spec.OnAllPartitions {
			return nil, false, nil
		}
		schema, name, err := s.tableName(x.Table)
		if err == nil {
			err = s.changeLocked(schema, name)
		}
		if err != nil {
			return nil, true, err
		}
		c, err := s.catalog()
		if err != nil {
			return nil, true, err
		}
		if t := c.Table(schema, name); t != nil && t.View == nil && t.Partitioning == nil {
			return nil, true, errNotPartitioned()
		}
		return ok(0, 0), true, ddlError(s.db.TruncateTable(schema, name), schema, name)
	}
	return nil, false, nil
}

// partitionUpkeep is ANALYZE, CHECK, OPTIMIZE and REPAIR PARTITION. Without names it is
// about all partitions.
func (s *Session) partitionUpkeep(n *ast.TableName, what string, names []string, binary bool) (*mysql.Result, error) {
	schema, name, err := s.tableName(n)
	if err != nil {
		return nil, err
	}
	c, err := s.catalog()
	if err != nil {
		return nil, err
	}
	full := schema + "." + name
	var rows []store.Row
	say := func(kind, text string) { rows = append(rows, listed(full, what, kind, text)) }
	done := func() (*mysql.Result, error) {
		return s.list(fixed("Table Op Msg_type Msg_text", rows), &ast.ShowStmt{}, nil, binary)
	}
	t := c.Table(schema, name)
	if t == nil || t.View != nil {
		if say("Error", "Table '"+full+"' doesn't exist"); t != nil {
			rows[0] = listed(full, what, "Error", "'"+full+"' is not BASE TABLE")
		}
		say("status", "Operation failed")
		return done()
	}
	if t.Partitioning == nil && s.maria() {
		return nil, errNotPartitioned()
	}
	if t.Partitioning == nil {
		say("Error", "Partition management on a not partitioned table is not possible")
		say("status", "Operation failed")
		return done()
	}
	var parts []int
	for _, n := range names {
		which := t.PartsNamed(n)
		if which == nil && s.maria() {
			say("error", "Wrong partition name or partition list")
			return done()
		}
		if which == nil {
			say("Error", "Error in list of partitions to "+full)
			say("status", "Operation failed")
			return done()
		}
		parts = append(parts, which...)
	}
	if names == nil {
		for i := range t.Leaves() {
			parts = append(parts, i)
		}
	}
	slices.Sort(parts)
	leaves := t.Partitioning.Leaves()
	unchecked := slices.DeleteFunc(slices.Compact(parts), func(i int) bool { return !leaves[i].Unchecked })
	switch what {
	case "analyze":
		s.db.ForgetStatistics(t)
	case "optimize":
		s.db.ForgetStatistics(t)
		say("note", "Table does not support optimize on partitions. All partitions will be rebuilt and analyzed.")
	case "check":
		// All others have only rows that belong there.
		for _, i := range unchecked {
			row, at, err := s.misplaced(t, i)
			if err != nil {
				return nil, err
			}
			if row != "" {
				found, upgrade := "Found a misplaced row in part "+itoa(i)+" should be in part "+itoa(at)+":\n"+row, "Table upgrade"
				if s.maria() {
					found, upgrade = "Found a misplaced row", "Upgrade"
				}
				say("error", found)
				say("error", "Partition "+leaves[i].Name+" returned error")
				say("error", upgrade+" required. Please do \"REPAIR TABLE `"+name+"`\" or dump/reload to fix it!")
				return done()
			}
		}
	case "repair":
		if len(unchecked) > 0 {
			err := s.db.AlterTable(schema, name, func(t *store.Table) (*store.Change, error) {
				if t.Partitioning == nil {
					return nil, errNotPartitioned()
				}
				a := &alteration{design: s.designOf(t), session: s, old: t, rewrite: true, partly: true, clause: "REPAIR PARTITION ALL"}
				a.partitioning = t.Partitioning.Copy()
				a.partitioning.Anew()
				return a.partitionChange()
			})
			if err != nil {
				return nil, ddlError(err, schema, name)
			}
		}
	}
	say("status", "OK")
	return done()
}

// misplaced looks for a row that does not belong to its part. It returns the columns that
// decide about that, and to which part it belongs.
func (s *Session) misplaced(t *store.Table, part int) (text string, at int, err error) {
	columns := partitionColumns(t.Partitioning)
	err = s.db.EachRow(t, part, func(row store.Row) (bool, error) {
		n, err := t.Locate(row)
		var none *store.NoPartitionError
		if errors.As(err, &none) {
			n, err = -1, nil
		}
		if err != nil || n == part {
			return err == nil, err
		}
		at = n
		for i, c := range t.Columns {
			if slices.Contains(columns, strings.ToLower(c.Name)) {
				text += cmp.Or(map[bool]string{true: " "}[text == ""], ", ") + c.Name + ":" + row[i].String()
			}
		}
		return false, nil
	})
	return text, at, toMySQL(err)
}

var errDifferentTables = func() error { return mysql.NewError(1736, "Tables have different definitions") }

// exchangePartition has a partition and a table change places.
func (s *Session) exchangePartition(table *ast.TableName, part string, with *ast.TableName, check bool) error {
	schema, name, err := s.tableName(table)
	if err != nil {
		return err
	}
	otherSchema, otherName, err := s.tableName(with)
	if err != nil {
		return err
	}
	for _, n := range [][2]string{{schema, name}, {otherSchema, otherName}} {
		if err := s.changeLocked(n[0], n[1]); err != nil {
			return err
		}
	}
	if schema == otherSchema && name == otherName {
		return mysql.NewError(1066, "Not unique table/alias: '"+otherName+"'")
	}
	if s.temps.Table(otherSchema, otherName) != nil {
		return mysql.NewError(1733, "Table to exchange with partition is temporary: '"+otherName+"'")
	}
	clause := "EXCHANGE PARTITION " + quoteName(part) + " WITH TABLE " + quoteName(otherSchema) + "." + quoteName(otherName)
	if !check {
		clause += " WITHOUT VALIDATION"
	}
	if err := s.countRows(otherSchema, otherName); err != nil {
		return err
	}
	err = s.db.MovePartition([2]string{schema, name}, [2]string{otherSchema, otherName}, func(t, o *store.Table) (*store.PartMove, error) {
		if t == nil {
			return nil, mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, name)
		}
		if o != nil && o.View == nil && o.Sequence == nil && t.Partitioning == nil {
			return nil, errNotPartitioned()
		}
		if err := s.exchangeable(o, otherSchema, otherName); err != nil {
			return nil, err
		}
		if err := s.loggable(t); err != nil {
			return nil, err
		}
		which := t.PartsNamed(part)
		if which == nil {
			return nil, errUnknownPartition(part, t.Name)
		}
		if t.Partitioning.Sub != nil && slices.ContainsFunc(t.Partitioning.Parts, func(x *store.Partition) bool { return strings.EqualFold(x.Name, part) }) {
			return nil, mysql.NewError(1734, "Subpartitioned table, use subpartition instead of partition")
		}
		if !sameLayout(t, o) {
			return nil, errDifferentTables()
		}
		m := &store.PartMove{Part: which[0], Unchecked: !check, Clause: clause}
		if m.Check, err = s.constraintsOnly(t, o); err != nil {
			return nil, err
		}
		if m.CheckPart, err = s.constraintsOnly(o, t); err != nil {
			return nil, err
		}
		if check {
			m.Check = both(m.Check, belongs(t, which[0]))
		}
		return m, nil
	})
	s.forgetMoved(schema, name, otherSchema, otherName)
	return ddlError(err, otherSchema, otherName)
}

// convertPartition has a partition become a table, or a table a partition, as MariaDB does.
// See conversion for how the statement arrives here.
func (s *Session) convertPartition(table *ast.TableName, spec *ast.AlterTableSpec) (done bool, err error) {
	part, checked := "", true
	with := spec.NewTable
	toTable := spec.Tp == ast.AlterTableExchangePartition && strings.HasPrefix(spec.PartitionNames[0].O, optionalMark)
	switch {
	case toTable:
		part = strings.TrimPrefix(spec.PartitionNames[0].O, optionalMark)
	case convertedTable(spec) != nil:
		with = convertedTable(spec)
		names := strings.Split(spec.PartDefinitions[0].Name.O, optionalMark)
		part, checked = names[1], names[4] != ""
	default:
		return false, nil
	}
	schema, name, err := s.tableName(table)
	if err != nil {
		return true, err
	}
	otherSchema, otherName, err := s.tableName(with)
	if err != nil {
		return true, err
	}
	for _, n := range [][2]string{{schema, name}, {otherSchema, otherName}} {
		if err := s.changeLocked(n[0], n[1]); err != nil {
			return true, err
		}
	}
	if s.temps.Table(otherSchema, otherName) != nil {
		return true, mysql.NewError(1733, "Table to exchange with partition is temporary: '"+otherName+"'")
	}
	if !toTable {
		if err := s.countRows(otherSchema, otherName); err != nil {
			return true, err
		}
	}
	err = s.db.MovePartition([2]string{schema, name}, [2]string{otherSchema, otherName}, func(t, o *store.Table) (*store.PartMove, error) {
		if t == nil {
			return nil, mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, name)
		}
		if toTable && o != nil {
			return nil, mysql.NewDefaultError(mysql.ER_TABLE_EXISTS_ERROR, otherName)
		}
		if !toTable {
			if err := s.exchangeable(o, otherSchema, otherName); err != nil {
				return nil, err
			}
		}
		if t.Partitioning == nil {
			return nil, errNotPartitioned()
		}
		by := t.Partitioning.By.Method
		if by != store.ByRange && by != store.ByList {
			return nil, mysql.NewError(1512, map[bool]string{true: "CONVERT PARTITION", false: "CONVERT TABLE TO PARTITION"}[toTable]+" can only be used on RANGE/LIST partitions")
		}
		if t.Partitioning.Sub != nil && toTable && !slices.ContainsFunc(t.Partitioning.Parts, func(x *store.Partition) bool { return strings.EqualFold(x.Name, part) }) {
			return nil, mysql.NewError(1507, "Wrong partition name or partition list")
		}
		if t.Partitioning.Sub != nil {
			return nil, mysql.NewError(4184, "Convert partition is not supported for subpartitioned table.")
		}
		if err := s.loggable(t); err != nil {
			return nil, err
		}
		a := &alteration{design: s.designOf(t), session: s, old: t, partly: true}
		p := t.Partitioning.Copy()
		a.partitioning = p
		m := &store.PartMove{Unchecked: !checked, Clause: "EXCHANGE PARTITION " + quoteName(part) + " WITH TABLE " + quoteName(otherSchema) + "." + quoteName(otherName) + " WITHOUT VALIDATION"}
		if toTable {
			if m.Part = slices.IndexFunc(p.Parts, func(x *store.Partition) bool { return strings.EqualFold(x.Name, part) }); m.Part < 0 {
				return nil, mysql.NewError(1507, "Wrong partition name or partition list")
			}
			if len(p.Parts) == 1 {
				return nil, mysql.NewError(1508, "Cannot remove all partitions, use DROP TABLE instead")
			}
			p.Parts = slices.Delete(p.Parts, m.Part, m.Part+1)
			m.Other = "DROP PARTITION " + quoteName(part)
			if m.Def, err = a.table(); err != nil {
				return nil, err
			}
			a.partitioning = nil
			m.Table, err = a.table()
			return m, err
		}
		definition := *spec.PartDefinitions[0]
		definition.Name = ast.NewCIStr(part)
		list := []*ast.PartitionDefinition{&definition}
		if err := a.kindOfValues(list, by); err != nil {
			return nil, err
		}
		added, err := s.partitions(list, p, a.design, 0, nil)
		if err != nil {
			return nil, err
		}
		if slices.ContainsFunc(p.Parts, func(x *store.Partition) bool { return x.Rest }) {
			return nil, unsupported("CONVERT TABLE for a table with a DEFAULT partition")
		}
		m.Part, m.Other = len(p.Parts), "ADD PARTITION "+s.inMySQL().partitionDefinitions(added, p)
		if p.Parts = append(p.Parts, added...); len(p.Parts) > store.MaxPartitions {
			return nil, errManyPartitions()
		}
		if err := checkPartitionNames(p); err != nil {
			return nil, err
		}
		if m.Def, err = a.table(); err == nil && !sameLayout(t, o) {
			err = errDifferentTables()
		} else if err == nil && checked {
			m.Check = belongs(m.Def.Bound(schema, name), m.Part)
		}
		return m, err
	})
	s.forgetMoved(schema, name, otherSchema, otherName)
	return true, ddlError(err, otherSchema, otherName)
}

// convertedTable returns the table of CONVERT TABLE, or nil.
func convertedTable(spec *ast.AlterTableSpec) *ast.TableName {
	if spec.Tp != ast.AlterTableAddPartitions || len(spec.PartDefinitions) != 1 {
		return nil
	}
	names := strings.Split(spec.PartDefinitions[0].Name.O, optionalMark)
	if len(names) != 5 {
		return nil
	}
	return &ast.TableName{Schema: ast.NewCIStr(names[2]), Name: ast.NewCIStr(names[3])}
}

// countRows has the number of rows of a table be known.
func (s *Session) countRows(schema, name string) error {
	c, err := s.catalog()
	if err != nil {
		return err
	}
	if t := c.Table(schema, name); t != nil && t.View == nil && t.Sequence == nil && t.Counting != store.Counted {
		return ddlError(s.db.CountRows(schema, name), schema, name)
	}
	return nil
}

// loggable refuses to change rows by changes of partitions that replicas do not have.
func (s *Session) loggable(t *store.Table) error {
	c, err := s.catalog()
	if err == nil && c.Binlog.On && slices.ContainsFunc(t.Partitioning.Parts, func(x *store.Partition) bool { return x.Rest }) {
		err = unsupported("this change of a table with a DEFAULT partition while there is a binary log")
	}
	return err
}

// exchangeable checks what may change places with a partition.
func (s *Session) exchangeable(o *store.Table, schema, name string) error {
	foreign := func() error {
		return mysql.NewError(1740, "Table to exchange with partition has foreign key references: '"+o.Name+"'")
	}
	switch {
	case o == nil:
		return mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, name)
	case o.View != nil && s.maria():
		return mysql.NewError(1347, "'"+schema+"."+name+"' is not of type 'BASE TABLE'")
	case o.View != nil || o.Sequence != nil:
		return mysql.NewError(1177, "Can't open table")
	case o.Partitioning != nil:
		return mysql.NewError(1732, "Table to exchange with partition is partitioned: '"+o.Name+"'")
	case len(o.ForeignKeys) > 0:
		return foreign()
	}
	c, err := s.catalog()
	if err == nil && len(c.Children(o.Schema, o.Name)) > 0 {
		err = foreign()
	}
	return err
}

// belongs returns what checks that rows belong to a part.
func belongs(t *store.Table, part int) func(store.Row) error {
	return func(row store.Row) error {
		n, err := t.Locate(row)
		if err == nil && n != part {
			return mysql.NewError(1737, "Found a row that does not match the partition")
		}
		return err
	}
}

func both(a, b func(store.Row) error) func(store.Row) error {
	if a == nil {
		return b
	}
	return func(row store.Row) error { return cmp.Or(a(row), b(row)) }
}

// constraintsOnly returns what checks rows for the constraints that t has and from, whose
// rows they are, does not have. It is nil if there are none. MariaDB does not check them.
func (s *Session) constraintsOnly(t, from *store.Table) (func(store.Row) error, error) {
	p, err := s.programFor(t)
	if err != nil || s.maria() {
		return nil, err
	}
	checks := slices.DeleteFunc(p.checks, func(c checked) bool {
		own := t.Checks[slices.IndexFunc(t.Checks, func(k *store.Check) bool { return k.Name == c.name })]
		return slices.ContainsFunc(from.Checks, func(k *store.Check) bool { return k.Expr == own.Expr && !k.NotEnforced })
	})
	if len(checks) == 0 {
		return nil, nil
	}
	only := &program{table: &store.Table{}, checks: checks}
	x := s.execution(nil, nil)
	return func(row store.Row) error { return only.finish(x, row, 1, false) }, nil
}

func (s *Session) forgetMoved(names ...string) {
	c, err := s.catalog()
	if err != nil {
		return
	}
	for i := 0; i < len(names); i += 2 {
		if t := c.Table(names[i], names[i+1]); t != nil {
			s.db.ForgetStatistics(t)
		}
	}
}

// sameLayout reports whether two tables have the same columns and indexes, so that the
// rows of one can be those of the other.
func sameLayout(a, b *store.Table) bool {
	if len(a.Indexes) != len(b.Indexes) || len(a.FullText) != len(b.FullText) || a.Collation != b.Collation {
		return false
	}
	return slices.EqualFunc(a.Columns, b.Columns, func(x, y *store.Column) bool {
		return strings.EqualFold(x.Name, y.Name) && x.Type == y.Type && x.Unsigned == y.Unsigned && x.Length == y.Length &&
			x.Scale == y.Scale && x.Binary == y.Binary && x.NotNull == y.NotNull && x.AutoInc == y.AutoInc && x.Hidden == y.Hidden &&
			x.Generated == y.Generated && x.Stored == y.Stored && x.Collation == y.Collation && slices.Equal(x.Members, y.Members) &&
			x.Exact == y.Exact && x.Compression.Same(y.Compression) && x.Storage == y.Storage
	}) && slices.Equal(a.PrimaryKey, b.PrimaryKey) && !slices.ContainsFunc(a.Indexes, func(ix *store.Index) bool {
		o := b.Index(ix.Name)
		return o == nil || ix.Unique != o.Unique || !slices.Equal(ix.Columns, o.Columns) || !slices.Equal(ix.Prefixes, o.Prefixes) || !slices.Equal(ix.Holds, o.Holds) || ix.State != o.State
	})
}

// partitionPrivileges returns what a user has to be allowed to do for ALTER TABLE.
func partitionPrivileges(x *ast.AlterTableStmt) store.Privilege {
	for _, spec := range x.Specs {
		switch spec.Tp {
		case ast.AlterTableCheckPartitions:
			return store.Select
		case ast.AlterTableOptimizePartition, ast.AlterTableRepairPartition:
			return store.Select | store.Insert
		case ast.AlterTableTruncatePartition:
			return store.Drop
		case ast.AlterTableDropPartition:
			return store.Alter | store.Drop
		case ast.AlterTableExchangePartition:
			return store.Alter | store.Drop | store.Insert | store.Create
		case ast.AlterTableAddPartitions:
			if convertedTable(spec) != nil {
				return store.Alter | store.Drop | store.Insert | store.Create
			}
		}
	}
	return store.Alter
}

// choosesOther reports whether KEY() takes another key than in the definition def and in
// the old one.
func (a *alteration) choosesOther(def *store.Table) bool {
	old, now := a.old.Partitioning, def.Partitioning
	if old == nil || now == nil {
		return false
	}
	return !slices.Equal(old.By.Chosen, now.By.Chosen) || now.Sub != nil && !slices.Equal(old.Sub.Chosen, now.Sub.Chosen)
}

// partitionChanges returns what the binary log says if a table is divided in another way.
func (s *Session) partitionChanges(old, new *store.Table) string {
	text := func(p *store.Partitioning) string {
		if p == nil {
			return ""
		}
		return strings.TrimSpace(s.inMySQL().partitionText(p))
	}
	before, now := text(old.Partitioning), text(new.Partitioning)
	switch {
	case now == before:
		return ""
	case now == "":
		return " REMOVE PARTITIONING"
	}
	return " " + now
}
