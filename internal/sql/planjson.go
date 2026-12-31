package sql

import (
	"bytes"
	"cmp"
	"encoding/json"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/pingcap/tidb/pkg/parser/ast"
)

// This file writes plans as JSON: in the first version of MySQL's format, in the present one,
// and as MariaDB does.

// object is a JSON object whose keys stay in order.
type object struct {
	keys   []string
	values []any
}

func (o *object) set(key string, value any) *object {
	o.keys, o.values = append(o.keys, key), append(o.values, value)
	return o
}

// some is set, unless the value is empty.
func (o *object) some(key string, value any) *object {
	switch v := value.(type) {
	case string:
		if v == "" {
			return o
		}
	case bool:
		if !v {
			return o
		}
	case []string:
		if len(v) == 0 {
			return o
		}
	case []any:
		if len(v) == 0 {
			return o
		}
	}
	return o.set(key, value)
}

func jsonQuoted(s string) string {
	var b bytes.Buffer
	w := json.NewEncoder(&b)
	w.SetEscapeHTML(false)
	_ = w.Encode(s) // strings always work
	return strings.TrimSuffix(b.String(), "\n")
}

// inline is an array of texts in one line.
type inline []string

// writeJSON writes a value as MySQL's and MariaDB's EXPLAIN do.
func writeJSON(b *strings.Builder, v any, depth int) {
	indent := strings.Repeat("  ", depth+1)
	list := func(open, end string, n int, each func(int)) {
		if b.WriteString(open); n == 0 {
			b.WriteString(end)
			return
		}
		for i := range n {
			if i > 0 {
				b.WriteByte(',')
			}
			b.WriteString("\n" + indent)
			each(i)
		}
		b.WriteString("\n" + indent[2:] + end)
	}
	switch v := v.(type) {
	case *object:
		list("{", "}", len(v.keys), func(i int) {
			b.WriteString(jsonQuoted(v.keys[i]) + ": ")
			writeJSON(b, v.values[i], depth+1)
		})
	case []any:
		list("[", "]", len(v), func(i int) { writeJSON(b, v[i], depth+1) })
	case []string:
		list("[", "]", len(v), func(i int) { b.WriteString(jsonQuoted(v[i])) })
	case inline:
		b.WriteByte('[')
		for i, s := range v {
			if i > 0 {
				b.WriteString(", ")
			}
			b.WriteString(jsonQuoted(s))
		}
		b.WriteByte(']')
	case string:
		b.WriteString(jsonQuoted(v))
	case bool:
		b.WriteString(strconv.FormatBool(v))
	case int:
		b.WriteString(strconv.Itoa(v))
	case int64:
		b.WriteString(strconv.FormatInt(v, 10))
	case float64:
		text := strconv.FormatFloat(v, 'g', -1, 64)
		if !strings.ContainsAny(text, ".e") {
			text += ".0"
		}
		b.WriteString(text)
	case json.Number:
		b.WriteString(string(v))
	default:
		b.WriteString("null")
	}
}

// jsonText is FORMAT=JSON in version 2 of the format, whose keys are in the order of a JSON
// column. FunDB's own are in objects called fundb.
func (e *explainer) jsonText() string {
	var convert func(s *planStep) any
	convert = func(s *planStep) any {
		all := map[string]any{"operation": s.text}
		for k, v := range s.keys {
			if v != "" {
				all[k] = v
			}
		}
		if s.heading != "" {
			all["heading"] = s.heading
		}
		if s.guessed {
			if all["estimated_rows"] = s.rows; s.cost > 0 {
				all["estimated_total_cost"] = s.cost
			}
		}
		if s.measured {
			all["actual_loops"] = s.loops
			if s.loops > 0 {
				per := func(n int64, unit float64) float64 { return float64(n) / float64(s.loops) / unit }
				all["actual_rows"], all["actual_first_row_ms"], all["actual_last_row_ms"] = per(s.seen, 1), per(s.first, 1e6), per(s.last, 1e6)
			}
		}
		if len(s.facts) > 0 {
			own := &object{}
			for _, f := range s.facts {
				own.set(f.name, f.value)
			}
			all["fundb"] = own
		}
		for name, list := range map[string][]*planStep{"inputs": s.inputs, "inputs_from_select_list": s.nested} {
			var steps []any
			for _, in := range list {
				steps = append(steps, convert(in))
			}
			if steps != nil {
				all[name] = steps
			}
		}
		return ordered(all)
	}
	kind := "select"
	switch p := e.plan.(type) {
	case *updatePlan:
		kind = "update"
	case *deletePlan:
		kind = "delete"
	case *insertPlan:
		if kind = "insert"; p.replace {
			kind = "replace"
		}
	}
	all := map[string]any{"query": e.st.node.Text(), "query_plan": convert(e.tree()), "query_type": kind, "json_schema_version": "2.0"}
	if e.measure != nil {
		own := (&object{}).set("time_ms", float64(e.took)/1e6)
		for _, f := range e.total() {
			own.set(f.name, f.value)
		}
		all["fundb"] = own
	}
	var b strings.Builder
	writeJSON(&b, ordered(all), 0)
	return b.String()
}

// ordered sorts keys as JSON columns do.
func ordered(all map[string]any) *object {
	o := &object{}
	for k := range all {
		if l, isList := all[k].([]string); isList && l == nil {
			continue
		}
		o.keys = append(o.keys, k)
	}
	slices.SortFunc(o.keys, func(a, b string) int { return cmp.Or(len(a)-len(b), strings.Compare(a, b)) })
	for _, k := range o.keys {
		o.values = append(o.values, all[k])
	}
	return o
}

// checked returns the conditions on the rows of a source, and at the last level those that
// are checked at the end.
func (b *block) checked(level int, f *sourceFacts) []*cond {
	if level < len(b.order)-1 {
		return slices.Concat(f.rest, b.sources[b.order[level]].nested)
	}
	return slices.Concat(f.rest, b.always, b.late)
}

// naked is a condition without the parentheses around it, as MariaDB writes it.
func naked(text string) string {
	depth := 0
	for i, c := range text {
		if c == '(' {
			depth++
		} else if c == ')' {
			depth--
		}
		if depth == 0 && i < len(text)-1 {
			return text
		}
	}
	return strings.TrimSuffix(strings.TrimPrefix(text, "("), ")")
}

func money(f float64) string { return strconv.FormatFloat(f, 'f', 2, 64) }

// oldText is FORMAT=JSON in version 1 of the format.
func (e *explainer) oldText() string {
	var query func(b *block) *object
	contents := func(o *object, b *block) *object {
		shown := map[*block]bool{}
		subs := func(where string) (list []any) {
			for _, sub := range b.subs {
				if shown[sub] || b.place(sub) != where {
					continue
				}
				shown[sub] = true
				list = append(list, (&object{}).set("dependent", sub.correlated).set("cacheable", !sub.correlated).set("query_block", query(sub)))
			}
			return list
		}
		if b.planned != nil {
			o.set("cost_info", (&object{}).set("query_cost", money(b.cost)))
		}
		if parts := b.parts(); parts != nil {
			distinct, word := false, "union"
			var list []any
			for i, p := range parts {
				if distinct = distinct || i > 0 && p.op != ast.UnionAll; p.op == ast.Except || p.op == ast.ExceptAll {
					word = "except"
				} else if p.op == ast.Intersect || p.op == ast.IntersectAll {
					word = "intersect"
				}
				list = append(list, (&object{}).set("dependent", p.block.correlated).set("cacheable", !p.block.correlated).set("query_block", query(p.block)))
			}
			return o.set(word+"_result", (&object{}).set("using_temporary_table", distinct || b.orderBy != nil).set("query_specifications", list))
		}
		if len(b.order) == 0 || b.counted || e.impossible(b) {
			switch {
			case b.counted:
				o.set("message", "Select tables optimized away")
			case len(b.order) == 0:
				o.set("message", "No tables used")
			default:
				o.set("message", "Impossible WHERE")
			}
			return o.some("optimized_away_subqueries", subs("condition")).some("select_list_subqueries", subs("projection"))
		}
		in := o
		if b.orderBy != nil {
			next := (&object{}).set("using_filesort", !b.sorted)
			in.set("ordering_operation", next)
			in = next
		}
		if b.distinct {
			next := (&object{}).set("using_temporary_table", true).set("using_filesort", false)
			in.set("duplicates_removal", next)
			in = next
		}
		if b.windows != nil {
			var list []any
			for _, w := range b.windows {
				list = append(list, (&object{}).set("name", "<unnamed window>").set("functions", []string{w.name}))
			}
			next := (&object{}).set("windows", list)
			in.set("windowing", next)
			in = next
		}
		if b.group != nil {
			next := (&object{}).set("using_temporary_table", true).set("using_filesort", false)
			in.set("grouping_operation", next)
			in = next
		}
		var tables []any
		for level, n := range b.order {
			src := b.sources[n]
			f := e.facts[src]
			if f == nil {
				continue
			}
			t := (&object{}).set("table_name", f.name).some("partitions", f.partitions).set("access_type", f.access).some("possible_keys", f.possible).
				some("key", f.key).some("used_key_parts", f.parts).some("key_length", f.keyLen).some("ref", f.refs)
			if f.rows >= 0 {
				t.set("rows_examined_per_scan", f.rows)
			}
			if b.planned != nil {
				t.set("rows_produced_per_join", int64(math.Round(src.expected)))
			}
			t.set("filtered", money(max(f.filtered, 0.01))).some("using_index", f.covering)
			if f.join != "" {
				t.set("using_join_buffer", "hash join")
			}
			if f.function != "" {
				t.set("table_function", f.function).set("using_temporary_table", true)
			}
			t.some("using_vector_index", f.vector).some("using_parallel_workers", f.parallel)
			if b.planned != nil {
				t.set("cost_info", (&object{}).set("read_cost", money(src.cost)).set("prefix_cost", money(src.total)))
			}
			var used []string
			if src.table != nil {
				for i, c := range src.table.Columns {
					if !c.Hidden && (src.used == nil || i < len(src.used) && src.used[i]) {
						used = append(used, c.Name)
					}
				}
			}
			t.some("used_columns", used)
			if text := e.condTexts(b, b.checked(level, f)); text != "()" {
				t.set("attached_condition", text)
			}
			if level == len(b.order)-1 {
				t.some("attached_subqueries", subs("condition"))
			}
			if d := src.derived; d != nil {
				t.set("materialized_from_subquery", (&object{}).set("using_temporary_table", true).set("dependent", d.correlated).
					set("cacheable", !d.correlated).set("query_block", query(d)))
			}
			tables = append(tables, (&object{}).set("table", t))
		}
		if len(tables) == 1 {
			one := tables[0].(*object)
			in.set("table", one.values[0])
		} else {
			in.set("nested_loop", tables)
		}
		return o.some("select_list_subqueries", subs("projection"))
	}
	busy := map[*block]bool{}
	query = func(b *block) *object {
		o := &object{}
		if b.parts() == nil {
			o.set("select_id", e.ids[b])
		}
		if busy[b] { // the recursive part of a WITH reads itself
			return o.set("message", "Recursive")
		}
		busy[b] = true
		defer delete(busy, b)
		return contents(o, b)
	}
	top := &object{}
	switch p := e.plan.(type) {
	case *selectPlan:
		top.set("query_block", query(p.block))
	case *updatePlan:
		top.set("query_block", contents((&object{}).set("select_id", 1).set("update", true), p.block))
	case *deletePlan:
		top.set("query_block", contents((&object{}).set("select_id", 1).set("delete", true), p.block))
	case *insertPlan:
		what := "insert"
		if p.replace {
			what = "replace"
		}
		q := (&object{}).set("select_id", 1).set("table", (&object{}).set(what, true).set("table_name", p.table.Name).set("access_type", "ALL"))
		if p.from != nil {
			q.set("insert_from", contents(&object{}, p.from))
		}
		top.set("query_block", q)
	}
	var b strings.Builder
	writeJSON(&b, top, 0)
	return b.String()
}

// mariaText is FORMAT=JSON of MariaDB, for EXPLAIN and for ANALYZE.
func (e *explainer) mariaText() string {
	analyze := e.measure != nil && e.measure.writes
	number := func(f float64) json.Number {
		return json.Number(strconv.FormatFloat(f, 'g', 10, 64))
	}
	millis := func(n int64) json.Number { return number(float64(n) / 1e6) }
	changing := "" // update or delete, until its table is written
	var query func(b *block) *object
	contents := func(o *object, b *block) *object {
		m := e.of(b)
		if parts := b.parts(); parts != nil {
			var ids []string
			var list []any
			word := "union"
			for i, p := range parts {
				ids = append(ids, itoa(e.ids[p.block]))
				if p.op == ast.Except || p.op == ast.ExceptAll {
					word = "except"
				} else if p.op == ast.Intersect || p.op == ast.IntersectAll {
					word = "intersect"
				}
				part := query(p.block)
				if i > 0 {
					part.set("operation", map[ast.SetOprType]string{ast.Union: "UNION", ast.UnionAll: "UNION", ast.Except: "EXCEPT", ast.ExceptAll: "EXCEPT",
						ast.Intersect: "INTERSECT", ast.IntersectAll: "INTERSECT"}[p.op])
				}
				list = append(list, (&object{}).set("query_block", part))
			}
			u := (&object{}).set("table_name", "<"+word+strings.Join(ids, ",")+">").set("access_type", "ALL")
			if analyze && m != nil {
				if u.set("r_loops", m.runs); m.runs > 0 {
					u.set("r_rows", number(float64(m.out)/float64(m.runs)))
				}
			}
			return o.set(word+"_result", u.set("query_specifications", list))
		}
		if b.planned != nil {
			o.set("cost", number(b.cost))
		}
		if analyze && m != nil {
			if o.set("r_loops", m.runs); m.runs > 0 {
				o.set("r_total_time_ms", millis(m.took))
			}
		}
		if b.having != nil {
			o.set("having_condition", e.exprText(b, b.having))
		}
		var subs []any
		if len(b.order) == 0 || b.counted || e.impossible(b) {
			what := "No tables used"
			if b.counted {
				what = "Select tables optimized away"
			} else if len(b.order) > 0 {
				what = "Impossible WHERE"
			}
			o.set("table", (&object{}).set("message", what))
		} else {
			in := o
			if b.orderBy != nil && !b.sorted {
				var keys []string
				for _, k := range b.orderBy {
					text := e.exprText(b, k.expr)
					if k.desc {
						text += " desc"
					}
					keys = append(keys, text)
				}
				next := (&object{}).set("sort_key", strings.Join(keys, ", "))
				if analyze && m != nil && m.runs > 0 {
					next.set("r_loops", m.runs).set("r_total_time_ms", millis(m.order.busy)).set("r_output_rows", number(float64(m.order.rows)/float64(m.runs)))
				}
				in.set("filesort", next)
				in = next
			}
			if b.windows != nil {
				next := &object{}
				in.set("window_functions_computation", next)
				in = next
			}
			if b.group != nil || b.distinct || b.windows != nil {
				next := &object{}
				in.set("temporary_table", next)
				in = next
			}
			var tables []any
			for level, n := range b.order {
				src := b.sources[n]
				f := e.facts[src]
				if f == nil {
					continue
				}
				t := &object{}
				if changing != "" && len(b.order) == 1 {
					t.set(changing, 1)
				}
				t.set("table_name", f.name)
				if f.partitions != nil {
					t.set("partitions", inline(f.partitions))
				}
				t.set("access_type", f.access)
				if f.possible != nil {
					t.set("possible_keys", inline(f.possible))
				}
				if t.some("key", f.key).some("key_length", f.keyLen); f.parts != nil {
					t.set("used_key_parts", inline(f.parts))
				}
				if f.refs != nil {
					t.set("ref", inline(f.refs))
				}
				if f.rows >= 0 {
					t.set("rows", f.rows)
				}
				if b.planned != nil {
					t.set("cost", number(src.total))
				}
				if analyze && m != nil {
					read, left := m.read(n)
					if t.set("r_loops", read.loops); read.loops > 0 {
						own := read.busy
						t.set("r_rows", number(float64(read.rows)/float64(read.loops)))
						t.set("r_table_time_ms", millis(own)).set("r_other_time_ms", millis(m.filters[n].busy+m.joins[n].busy))
						share := 100.0
						if read.rows > 0 {
							share = 100 * float64(left) / float64(read.rows)
						}
						t.set("filtered", number(f.filtered)).set("r_filtered", number(share))
					}
					t.set("r_requests", m.reads[n].Requests).set("r_bytes_read", m.reads[n].Read)
					if n == b.order[0] && m.workers > 0 {
						t.set("r_workers", m.workers)
					}
				} else {
					t.set("filtered", number(f.filtered))
				}
				text := naked(e.condTexts(b, b.checked(level, f)))
				hashed := f.join != ""
				if text != "" && !hashed {
					t.set("attached_condition", text)
				}
				t.some("using_index", f.covering).some("table_function", f.function)
				if d := src.derived; d != nil {
					t.set("materialized", (&object{}).set("query_block", query(d)))
				}
				if !hashed {
					tables = append(tables, (&object{}).set("table", t))
					continue
				}
				kind := "BNL"
				if src.hash != nil {
					kind = "BNLH"
				}
				j := (&object{}).set("table", t).set("buffer_type", "flat").set("join_type", kind)
				if text != "" {
					j.set("attached_condition", text)
				}
				tables = append(tables, (&object{}).set("block-nl-join", j))
			}
			if changing != "" && len(b.order) == 1 {
				in.set("table", tables[0].(*object).values[0])
			} else {
				in.set("nested_loop", tables)
			}
			changing = ""
		}
		for _, sub := range b.subs {
			subs = append(subs, (&object{}).set("query_block", query(sub)))
			if w := e.of(b.whole); w != nil && w.runs > 0 {
				subs = append(subs, (&object{}).set("query_block", query(sub.whole)))
			}
		}
		return o.some("subqueries", subs)
	}
	busy := map[*block]bool{}
	query = func(b *block) *object {
		o := &object{}
		if b.parts() == nil {
			o.set("select_id", e.ids[b])
		}
		if busy[b] {
			return o
		}
		busy[b] = true
		defer delete(busy, b)
		return contents(o, b)
	}
	top := &object{}
	if analyze {
		top.set("query_optimization", (&object{}).set("r_total_time_ms", millis(max(0, int64(e.took-e.measure.took)))))
	}
	first := (&object{}).set("select_id", 1)
	target := func(what, name string) *object {
		if analyze {
			first.set("r_total_time_ms", millis(int64(e.took/time.Nanosecond)))
		}
		return first.set("table", (&object{}).set(what, 1).set("table_name", name))
	}
	switch p := e.plan.(type) {
	case *selectPlan:
		first = query(p.block)
	case *updatePlan:
		if changing = "update"; len(p.order) > 1 {
			first.set(changing, 1)
		}
		contents(first, p.block)
	case *deletePlan:
		if changing = "delete"; len(p.order) > 1 {
			first.set(changing, 1)
		}
		contents(first, p.block)
	case *insertPlan:
		if p.from != nil {
			first = query(p.from)
			break
		}
		target("insert", p.table.Name)
	}
	top.set("query_block", first)
	if analyze {
		own := &object{}
		for _, f := range e.total() {
			own.set("r_"+f.name, f.value)
		}
		top.set("fundb", own)
	}
	var b strings.Builder
	writeJSON(&b, top, 0)
	return b.String()
}
