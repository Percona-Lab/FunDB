package main

import (
	"database/sql"
	"errors"
	"fmt"
	"math/rand/v2"
	"strings"
	"time"
)

// The data follow the rules of TPC-H for sizes and values, with random numbers
// of our own. They are the same in every run.

var (
	regions = strings.Fields("AFRICA AMERICA ASIA EUROPE MIDDLE_EAST")
	nations = strings.Fields("ALGERIA:0 ARGENTINA:1 BRAZIL:1 CANADA:1 EGYPT:4 ETHIOPIA:0 FRANCE:3 GERMANY:3 INDIA:2 INDONESIA:2 IRAN:4 IRAQ:4 JAPAN:2 JORDAN:4 KENYA:0 MOROCCO:0 MOZAMBIQUE:0 PERU:1 CHINA:2 ROMANIA:3 SAUDI_ARABIA:4 VIETNAM:2 RUSSIA:3 UNITED_KINGDOM:3 UNITED_STATES:1")
	colors  = strings.Fields("almond antique aquamarine azure beige bisque black blanched blue blush brown burlywood burnished chartreuse chiffon chocolate coral cornflower cornsilk cream cyan dark deep dim dodger drab firebrick floral forest frosted gainsboro ghost goldenrod green grey honeydew hot indian ivory khaki lace lavender lawn lemon light lime linen magenta maroon medium metallic midnight mint misty moccasin navajo navy olive orange orchid pale papaya peach peru pink plum powder puff purple red rose rosy royal saddle salmon sandy seashell sienna sky slate smoke snow spring steel tan thistle tomato turquoise violet wheat white yellow")
	words   = strings.Fields("furiously quickly carefully slyly blithely special pending express regular ironic final bold even silent unusual packages requests accounts deposits foxes ideas theodolites pinto beans instructions dependencies excuses platelets asymptotes courts dolphins sleep wake nag haggle use boost detect integrate about above according across after against along among around")
	types   = [][]string{strings.Fields("STANDARD SMALL MEDIUM LARGE ECONOMY PROMO"), strings.Fields("ANODIZED BURNISHED PLATED POLISHED BRUSHED"), strings.Fields("TIN NICKEL BRASS STEEL COPPER")}
	boxes   = [][]string{strings.Fields("SM LG MED JUMBO WRAP"), strings.Fields("CASE BOX BAG JAR PKG PACK CAN DRUM")}
	markets = strings.Fields("AUTOMOBILE BUILDING FURNITURE MACHINERY HOUSEHOLD")
	urgency = strings.Fields("1-URGENT 2-HIGH 3-MEDIUM 4-NOT_SPECIFIED 5-LOW")
	advice  = strings.Fields("DELIVER_IN_PERSON COLLECT_COD NONE TAKE_BACK_RETURN")
	modes   = strings.Fields("REG_AIR AIR RAIL SHIP TRUCK MAIL FOB")
)

type table struct{ name, columns, keys string }

var hTables = []table{
	{"region", "r_regionkey INT NOT NULL PRIMARY KEY, r_name CHAR(25) NOT NULL, r_comment VARCHAR(152)", ""},
	{"nation", "n_nationkey INT NOT NULL PRIMARY KEY, n_name CHAR(25) NOT NULL, n_regionkey INT NOT NULL, n_comment VARCHAR(152)", "KEY (n_regionkey)"},
	{"supplier", "s_suppkey INT NOT NULL PRIMARY KEY, s_name CHAR(25) NOT NULL, s_address VARCHAR(40) NOT NULL, s_nationkey INT NOT NULL, s_phone CHAR(15) NOT NULL, s_acctbal DECIMAL(15,2) NOT NULL, s_comment VARCHAR(101) NOT NULL", "KEY (s_nationkey)"},
	{"part", "p_partkey INT NOT NULL PRIMARY KEY, p_name VARCHAR(55) NOT NULL, p_mfgr CHAR(25) NOT NULL, p_brand CHAR(10) NOT NULL, p_type VARCHAR(25) NOT NULL, p_size INT NOT NULL, p_container CHAR(10) NOT NULL, p_retailprice DECIMAL(15,2) NOT NULL, p_comment VARCHAR(23) NOT NULL", ""},
	{"partsupp", "ps_partkey INT NOT NULL, ps_suppkey INT NOT NULL, ps_availqty INT NOT NULL, ps_supplycost DECIMAL(15,2) NOT NULL, ps_comment VARCHAR(199) NOT NULL, PRIMARY KEY (ps_partkey, ps_suppkey)", "KEY (ps_suppkey)"},
	{"customer", "c_custkey INT NOT NULL PRIMARY KEY, c_name VARCHAR(25) NOT NULL, c_address VARCHAR(40) NOT NULL, c_nationkey INT NOT NULL, c_phone CHAR(15) NOT NULL, c_acctbal DECIMAL(15,2) NOT NULL, c_mktsegment CHAR(10) NOT NULL, c_comment VARCHAR(117) NOT NULL", "KEY (c_nationkey)"},
	{"orders", "o_orderkey INT NOT NULL PRIMARY KEY, o_custkey INT NOT NULL, o_orderstatus CHAR(1) NOT NULL, o_totalprice DECIMAL(15,2) NOT NULL, o_orderdate DATE NOT NULL, o_orderpriority CHAR(15) NOT NULL, o_clerk CHAR(15) NOT NULL, o_shippriority INT NOT NULL, o_comment VARCHAR(79) NOT NULL", "KEY (o_custkey), KEY (o_orderdate)"},
	{"lineitem", "l_orderkey INT NOT NULL, l_partkey INT NOT NULL, l_suppkey INT NOT NULL, l_linenumber INT NOT NULL, l_quantity DECIMAL(15,2) NOT NULL, l_extendedprice DECIMAL(15,2) NOT NULL, l_discount DECIMAL(15,2) NOT NULL, l_tax DECIMAL(15,2) NOT NULL, l_returnflag CHAR(1) NOT NULL, l_linestatus CHAR(1) NOT NULL, l_shipdate DATE NOT NULL, l_commitdate DATE NOT NULL, l_receiptdate DATE NOT NULL, l_shipinstruct CHAR(25) NOT NULL, l_shipmode CHAR(10) NOT NULL, l_comment VARCHAR(44) NOT NULL, PRIMARY KEY (l_orderkey, l_linenumber)",
		"KEY (l_partkey, l_suppkey), KEY (l_suppkey), KEY (l_shipdate)"},
}

type generator struct {
	*rand.Rand
	scale float64
	emit  func(table string, row string) error
}

func (g *generator) between(a, b int) int { return a + g.IntN(b-a+1) }

func (g *generator) one(list []string) string {
	return strings.ReplaceAll(list[g.IntN(len(list))], "_", " ")
}

func (g *generator) text(limit int) string {
	n := g.between(limit*2/5, limit)
	var b strings.Builder
	for b.Len() < n {
		b.WriteString(g.one(words) + " ")
	}
	return strings.TrimSpace(b.String()[:n])
}

func (g *generator) phone(nation int) string {
	return fmt.Sprintf("%d-%03d-%03d-%04d", nation+10, g.between(100, 999), g.between(100, 999), g.between(1000, 9999))
}

func (g *generator) balance() string { return money(g.between(-99999, 999999)) }

func money(cents int) string {
	sign := ""
	if cents < 0 {
		sign, cents = "-", -cents
	}
	return fmt.Sprintf("%s%d.%02d", sign, cents/100, cents%100)
}

func price(part int) int { return 90000 + part/10%20001 + 100*(part%1000) }

func (g *generator) count(base int) int { return max(1, int(float64(base)*g.scale)) }

// supplierOf returns the i-th of the four suppliers of a part.
func supplierOf(part, i, suppliers int) int {
	return (part+i*(suppliers/4+(part-1)/suppliers))%suppliers + 1
}

func newGenerator(scale float64, emit func(table, row string) error) *generator {
	return &generator{Rand: rand.New(rand.NewPCG(1, 2)), scale: scale, emit: emit}
}

func (g *generator) all() error {
	var err error
	add := func(table, format string, args ...any) {
		if err == nil {
			err = g.emit(table, fmt.Sprintf(format, args...))
		}
	}
	for i, r := range regions {
		add("region", "(%d,'%s','%s')", i, strings.ReplaceAll(r, "_", " "), g.text(100))
	}
	for i, n := range nations {
		name, region, _ := strings.Cut(n, ":")
		add("nation", "(%d,'%s',%s,'%s')", i, strings.ReplaceAll(name, "_", " "), region, g.text(100))
	}
	suppliers, parts, customers, orders := max(4, g.count(10000)), g.count(200000), g.count(150000), g.count(1500000)
	for i := 1; i <= suppliers; i++ {
		nation, comment := g.IntN(25), g.text(80)
		if i%100 == 7 {
			comment = "quickly Customer final Complaints " + comment[:20]
		}
		add("supplier", "(%d,'Supplier#%09d','%s',%d,'%s',%s,'%s')", i, i, g.text(30), nation, g.phone(nation), g.balance(), comment)
	}
	for i := 1; i <= parts; i++ {
		name := make([]string, 5)
		for j, p := range g.Perm(len(colors))[:5] {
			name[j] = colors[p]
		}
		m := g.between(1, 5)
		add("part", "(%d,'%s','Manufacturer#%d','Brand#%d%d','%s %s %s',%d,'%s %s',%s,'%s')", i, strings.Join(name, " "), m, m, g.between(1, 5),
			g.one(types[0]), g.one(types[1]), g.one(types[2]), g.between(1, 50), g.one(boxes[0]), g.one(boxes[1]), money(price(i)), g.text(20))
		seen := map[int]bool{}
		for j := range 4 {
			if s := supplierOf(i, j, suppliers); !seen[s] {
				seen[s] = true
				add("partsupp", "(%d,%d,%d,%s,'%s')", i, s, g.between(1, 9999), money(g.between(100, 100000)), g.text(120))
			}
		}
	}
	for i := 1; i <= customers; i++ {
		nation := g.IntN(25)
		add("customer", "(%d,'Customer#%09d','%s',%d,'%s',%s,'%s','%s')", i, i, g.text(30), nation, g.phone(nation), g.balance(), g.one(markets), g.text(100))
	}
	start := time.Date(1992, 1, 1, 0, 0, 0, 0, time.UTC)
	now := time.Date(1995, 6, 17, 0, 0, 0, 0, time.UTC)
	day := func(t time.Time) string { return t.Format("2006-01-02") }
	for i := range orders {
		key := i/8*32 + i%8 + 1
		customer := g.between(1, customers)
		for customer%3 == 0 && customers > 2 {
			customer = g.between(1, customers)
		}
		date := start.AddDate(0, 0, g.IntN(2406))
		total, open := 0, 0
		lines := g.between(1, 7)
		var items []string
		for l := 1; l <= lines; l++ {
			part := g.between(1, parts)
			quantity, discount, tax := g.between(1, 50), g.between(0, 10), g.between(0, 8)
			amount := quantity * price(part)
			total += amount * (100 - discount) / 100 * (100 + tax) / 100
			ship := date.AddDate(0, 0, g.between(1, 121))
			commit, receipt := date.AddDate(0, 0, g.between(30, 90)), ship.AddDate(0, 0, g.between(1, 30))
			flag, status := "N", "F"
			if !receipt.After(now) {
				flag = []string{"R", "A"}[g.IntN(2)]
			}
			if ship.After(now) {
				status = "O"
				open++
			}
			items = append(items, fmt.Sprintf("(%d,%d,%d,%d,%d,%s,0.%02d,0.%02d,'%s','%s','%s','%s','%s','%s','%s','%s')", key, part, supplierOf(part, g.IntN(4), suppliers), l,
				quantity, money(amount), discount, tax, flag, status, day(ship), day(commit), day(receipt), g.one(advice), g.one(modes), g.text(40)))
		}
		status := "P"
		if open == 0 {
			status = "F"
		} else if open == lines {
			status = "O"
		}
		add("orders", "(%d,%d,'%s',%s,'%s','%s','Clerk#%09d',0,'%s')", key, customer, status, money(total), day(date), g.one(urgency), g.between(1, g.count(1000)), g.text(75))
		for _, item := range items {
			add("lineitem", "%s", item)
		}
	}
	return err
}

// load creates the tables in a new database and fills them.
func load(db *sql.DB, name string, tables []table, indexes bool, rows func(emit func(table, row string) error) error) error {
	for _, q := range []string{"DROP DATABASE IF EXISTS " + name, "CREATE DATABASE " + name, "USE " + name} {
		if _, err := db.Exec(q); err != nil {
			return err
		}
	}
	for _, t := range tables {
		columns := t.columns
		if indexes && t.keys != "" {
			columns += ", " + t.keys
		}
		if _, err := db.Exec("CREATE TABLE " + t.name + " (" + columns + ") DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin"); err != nil {
			return err
		}
	}
	waiting := map[string][]string{}
	flush := func(table string) error {
		if len(waiting[table]) == 0 {
			return nil
		}
		_, err := db.Exec("INSERT INTO " + table + " VALUES " + strings.Join(waiting[table], ","))
		waiting[table] = waiting[table][:0]
		return err
	}
	err := rows(func(table, row string) error {
		if waiting[table] = append(waiting[table], row); len(waiting[table]) < 500 {
			return nil
		}
		return flush(table)
	})
	if err != nil {
		return err
	}
	for _, t := range tables {
		if err := flush(t.name); err != nil {
			return err
		}
	}
	for _, t := range tables {
		rows, err := db.Query("ANALYZE TABLE " + t.name)
		if err != nil {
			return err
		}
		rows.Close()
	}
	return nil
}

// duplicate makes to's database name a copy of from's.
func duplicate(from, to *sql.DB, name string) error {
	for _, q := range []string{"DROP DATABASE IF EXISTS " + name, "CREATE DATABASE " + name, "USE " + name} {
		if _, err := to.Exec(q); err != nil {
			return err
		}
	}
	var names []string
	list, err := from.Query("SHOW FULL TABLES WHERE Table_type = 'BASE TABLE'")
	if err != nil {
		return err
	}
	for list.Next() {
		var table, kind string
		if err := list.Scan(&table, &kind); err != nil {
			return err
		}
		names = append(names, table)
	}
	for _, table := range names {
		var definition string
		if err := from.QueryRow("SHOW CREATE TABLE "+table).Scan(&table, &definition); err != nil {
			return err
		}
		if _, err := to.Exec(strings.Replace(definition, "ENGINE=FoundationDB", "ENGINE=InnoDB", 1)); err != nil {
			return err
		}
		rows, err := from.Query("SELECT * FROM " + table)
		if err != nil {
			return err
		}
		columns, _ := rows.Columns()
		vals, args := make([]sql.NullString, len(columns)), make([]any, len(columns))
		for i := range vals {
			args[i] = &vals[i]
		}
		var tuples []string
		flush := func() error {
			if len(tuples) == 0 {
				return nil
			}
			_, err := to.Exec("INSERT INTO " + table + " VALUES " + strings.Join(tuples, ","))
			tuples = tuples[:0]
			return err
		}
		for rows.Next() {
			if err := rows.Scan(args...); err != nil {
				return err
			}
			row := make([]string, len(vals))
			for i, v := range vals {
				if row[i] = "NULL"; v.Valid {
					row[i] = "'" + strings.NewReplacer(`\`, `\\`, `'`, `''`).Replace(v.String) + "'"
				}
			}
			if tuples = append(tuples, "("+strings.Join(row, ",")+")"); len(tuples) == 1000 {
				if err := flush(); err != nil {
					return err
				}
			}
		}
		if err := errors.Join(rows.Err(), flush()); err != nil {
			return err
		}
		if _, err := to.Exec("ANALYZE TABLE " + table); err != nil {
			return err
		}
	}
	return nil
}
