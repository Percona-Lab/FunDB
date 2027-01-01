package server

import (
	"fmt"
	"io"
	"net/http"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Probe lets tests look into a server and have it fail at certain points. A server only has it
// if the environment variable FUNDB_TEST_LISTEN is set. test/README.md describes it.
type Probe struct {
	DB *store.DB

	fault atomic.Bool // has been reached
}

// ServeHTTP implements http.Handler.
func (p *Probe) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	text, err := p.answer(r.Method+" "+r.URL.Path, r.URL.Query())
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	io.WriteString(w, text+"\n")
}

func (p *Probe) answer(what string, q url.Values) (string, error) {
	d := p.DB
	if name := q.Get("tenant"); name != "" {
		list, err := d.Tenants()
		if err != nil {
			return "", err
		}
		i := slices.IndexFunc(list, func(x *store.Tenant) bool { return x.Name == name })
		if i < 0 {
			return "", fmt.Errorf("no tenant %s", name)
		}
		d = d.Tenant(list[i])
	}
	number := func(name string) int64 { n, _ := strconv.ParseInt(q.Get(name), 10, 64); return n }
	schema, table := q.Get("schema"), q.Get("table")
	switch what {
	case "GET /":
		return "FunDB", nil
	case "GET /check":
		return check(d, schema, table)
	case "GET /keys":
		n, err := count(d, q.Get("of"), number("id"))
		return strconv.Itoa(n), err
	case "GET /clusters":
		open, closed, entries, err := d.VectorClusters(schema, table, q.Get("index"))
		return fmt.Sprint(open, closed, entries), err
	case "GET /peers":
		if d.Peers() == nil {
			return "0", nil
		}
		return strconv.Itoa(d.Peers().Count()), nil
	case "POST /leave":
		if d.Peers() != nil {
			d.Peers().Leave()
		}
		return "", nil
	case "POST /age":
		return "", d.AgePrepared(int(number("seconds")))
	case "POST /adopt":
		return "", d.AdoptAll()
	case "POST /load-memory":
		return fmt.Sprint(store.LoadMemory.Swap(number("bytes"))), nil
	case "GET /fault":
		return strconv.FormatBool(p.fault.Load()), nil
	case "POST /fault":
		return "", p.fail(d, q.Get("at"), number("after"))
	}
	return "", fmt.Errorf("there is no %s", what)
}

// fail has the server give up work at a point as if it was gone, after it has passed that
// point a number of times.
func (p *Probe) fail(d *store.DB, at string, after int64) error {
	p.fault.Store(false)
	if at == "vectors" {
		reached := d.StopVectorsAfter(int(after))
		go func() { <-reached; p.fault.Store(true) }()
		return nil
	}
	stage, large := strings.CutPrefix(at, "large.")
	if !large || !slices.Contains([]string{"staged", "marked", "open", "moving"}, stage) {
		return fmt.Errorf("there is no point %q", at)
	}
	var passed atomic.Int64
	d.StopLarge(func(s string) bool {
		if s != stage || passed.Add(1) != after+1 {
			return false
		}
		p.fault.Store(true)
		return true
	})
	return nil
}

// check has a line for each row or index entry that does not fit, of one table or all of a
// schema, after one with the number of rows and of tables whose rows are not counted.
func check(d *store.DB, schema, table string) (string, error) {
	c, err := d.Current()
	if err != nil {
		return "", err
	}
	tables := []string{table}
	if table == "" {
		if tables = nil; c.Schemas[schema] != nil {
			for name := range c.Schemas[schema].Tables {
				tables = append(tables, name)
			}
		}
	}
	all, uncounted, lines := 0, 0, ""
	for _, name := range tables {
		rows, bad, err := d.CheckTable(schema, name)
		if err == store.ErrNoTable && table == "" { // dropped since
			continue
		}
		if err != nil {
			return "", fmt.Errorf("table %s: %w", name, err)
		}
		if t := c.Table(schema, name); t != nil && t.Counting != 2 {
			uncounted++
		}
		all += rows
		for _, v := range bad[:min(len(bad), 20)] {
			lines += fmt.Sprintf("\ntable %s: %s", name, v)
		}
	}
	return fmt.Sprint(all, uncounted) + lines, nil
}

// count counts keys of a kind.
func count(d *store.DB, of string, id int64) (int, error) {
	switch of {
	case "orphans":
		if _, err := d.Current(); err != nil {
			return 0, err
		}
		return d.Orphans()
	case "history":
		return d.HistoryKeys()
	case "large":
		return d.LargeKeys()
	case "past":
		return d.PastKeys()
	case "log":
		return d.LogBodies()
	case "prepared":
		return d.PreparedKeys()
	case "events":
		states, err := d.EventStates()
		return len(states), err
	case "tenant":
		return d.TenantKeys(id)
	}
	return 0, fmt.Errorf("there are no keys of %q", of)
}
