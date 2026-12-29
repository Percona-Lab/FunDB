package main

import (
	"fmt"
	"math/rand/v2"
	"strings"
	"time"
)

// The Star Schema Benchmark of O'Neil, O'Neil, Chen and Revilak
// (https://www.cs.umb.edu/~poneil/StarSchemaB.PDF): TPC-H's data as one large
// table with four dimensions around it.

var starTables = []table{
	{"dates", "d_datekey INT NOT NULL PRIMARY KEY, d_date VARCHAR(18) NOT NULL, d_dayofweek VARCHAR(9) NOT NULL, d_month VARCHAR(9) NOT NULL, d_year INT NOT NULL, d_yearmonthnum INT NOT NULL, d_yearmonth CHAR(7) NOT NULL, d_daynuminweek INT NOT NULL, d_daynuminmonth INT NOT NULL, d_daynuminyear INT NOT NULL, d_monthnuminyear INT NOT NULL, d_weeknuminyear INT NOT NULL, d_sellingseason VARCHAR(12) NOT NULL, d_lastdayinmonthfl INT NOT NULL, d_holidayfl INT NOT NULL, d_weekdayfl INT NOT NULL", ""},
	{"customer", "c_custkey INT NOT NULL PRIMARY KEY, c_name VARCHAR(25) NOT NULL, c_address VARCHAR(25) NOT NULL, c_city CHAR(10) NOT NULL, c_nation VARCHAR(15) NOT NULL, c_region VARCHAR(12) NOT NULL, c_phone CHAR(15) NOT NULL, c_mktsegment CHAR(10) NOT NULL", ""},
	{"supplier", "s_suppkey INT NOT NULL PRIMARY KEY, s_name CHAR(25) NOT NULL, s_address VARCHAR(25) NOT NULL, s_city CHAR(10) NOT NULL, s_nation VARCHAR(15) NOT NULL, s_region VARCHAR(12) NOT NULL, s_phone CHAR(15) NOT NULL", ""},
	{"part", "p_partkey INT NOT NULL PRIMARY KEY, p_name VARCHAR(22) NOT NULL, p_mfgr CHAR(6) NOT NULL, p_category CHAR(7) NOT NULL, p_brand1 CHAR(9) NOT NULL, p_color VARCHAR(11) NOT NULL, p_type VARCHAR(25) NOT NULL, p_size INT NOT NULL, p_container CHAR(10) NOT NULL", ""},
	{"lineorder", "lo_orderkey BIGINT NOT NULL, lo_linenumber INT NOT NULL, lo_custkey INT NOT NULL, lo_partkey INT NOT NULL, lo_suppkey INT NOT NULL, lo_orderdate INT NOT NULL, lo_orderpriority CHAR(15) NOT NULL, lo_shippriority CHAR(1) NOT NULL, lo_quantity INT NOT NULL, lo_extendedprice INT NOT NULL, lo_ordtotalprice INT NOT NULL, lo_discount INT NOT NULL, lo_revenue INT NOT NULL, lo_supplycost INT NOT NULL, lo_tax INT NOT NULL, lo_commitdate INT NOT NULL, lo_shipmode CHAR(10) NOT NULL, PRIMARY KEY (lo_orderkey, lo_linenumber)",
		"KEY (lo_custkey), KEY (lo_partkey), KEY (lo_suppkey), KEY (lo_orderdate)"},
}

type star struct{ *generator }

func newStar(scale float64) star {
	return star{&generator{Rand: rand.New(rand.NewPCG(3, 4)), scale: scale}}
}

// place returns a city, its nation and its region.
func (g star) place() (nationKey int, city, nation, region string) {
	nationKey = g.IntN(len(nations))
	name, at, _ := strings.Cut(strings.ReplaceAll(nations[nationKey], "_", " "), ":")
	return nationKey, fmt.Sprintf("%-9.9s%d", name, g.IntN(10)), fmt.Sprintf("%.15s", name), strings.ReplaceAll(regions[at[0]-'0'], "_", " ")
}

func (g star) all(emit func(table, row string) error) error {
	var err error
	add := func(table, format string, args ...any) {
		if err == nil {
			err = emit(table, fmt.Sprintf(format, args...))
		}
	}
	var days []int
	for d := time.Date(1992, 1, 1, 0, 0, 0, 0, time.UTC); d.Year() < 1999; d = d.AddDate(0, 0, 1) {
		key := d.Year()*10000 + int(d.Month())*100 + d.Day()
		days = append(days, key)
		season := map[time.Month]string{12: "Christmas", 1: "Winter", 2: "Winter", 3: "Spring", 4: "Spring", 5: "Spring", 6: "Summer", 7: "Summer", 8: "Summer"}[d.Month()]
		if season == "" {
			season = "Fall"
		}
		flag := func(b bool) int {
			if b {
				return 1
			}
			return 0
		}
		add("dates", "(%d,'%s','%s','%s',%d,%d,'%s',%d,%d,%d,%d,%d,'%s',%d,%d,%d)", key, d.Format("January 2, 2006"), d.Weekday(), d.Month(), d.Year(), d.Year()*100+int(d.Month()),
			d.Format("Jan2006"), int(d.Weekday())+1, d.Day(), d.YearDay(), int(d.Month()), (d.YearDay()-1)/7+1, season, flag(d.AddDate(0, 0, 1).Day() == 1), flag(g.IntN(30) == 0), flag(d.Weekday()%6 != 0))
	}
	customers, suppliers, parts, orders := g.count(30000), max(20, g.count(2000)), max(2000, g.count(200000)), g.count(1500000)
	for i := 1; i <= customers; i++ {
		key, city, nation, region := g.place()
		add("customer", "(%d,'Customer#%09d','%s','%s','%s','%s','%s','%s')", i, i, g.text(20), city, nation, region, g.phone(key), g.one(markets))
	}
	for i := 1; i <= suppliers; i++ {
		key, city, nation, region := g.place()
		add("supplier", "(%d,'Supplier#%09d','%s','%s','%s','%s','%s')", i, i, g.text(20), city, nation, region, g.phone(key))
	}
	for i := 1; i <= parts; i++ {
		m, c := g.between(1, 5), g.between(1, 5)
		add("part", "(%d,'%s %s','MFGR#%d','MFGR#%d%d','MFGR#%d%d%d','%s','%s %s %s',%d,'%s %s')", i, g.one(colors), g.one(colors), m, m, c, m, c, g.between(1, 40), g.one(colors),
			g.one(types[0]), g.one(types[1]), g.one(types[2]), g.between(1, 50), g.one(boxes[0]), g.one(boxes[1]))
	}
	for i := 1; i <= orders; i++ {
		customer, day := g.between(1, customers), g.IntN(len(days)-90)
		lines, priority, total := g.between(1, 7), g.one(urgency), 0
		row := make([]string, lines)
		for l := range row {
			part, quantity, discount, tax := g.between(1, parts), g.between(1, 50), g.between(0, 10), g.between(0, 8)
			amount := quantity * price(part)
			total += amount
			row[l] = fmt.Sprintf("%d,%d,%d,%d,%d,%d,'%s','0',%d,%d,%%d,%d,%d,%d,%d,%d,'%s'", i, l+1, customer, part, g.between(1, suppliers), days[day], priority,
				quantity, amount, discount, amount*(100-discount)/100, price(part)*6/10, tax, days[day+g.between(30, 90)-1], g.one(modes))
		}
		for _, r := range row {
			add("lineorder", "("+r+")", total)
		}
	}
	return err
}

var starQueries = []query{
	{"q1.1", `select sum(lo_extendedprice*lo_discount) as revenue from lineorder, dates where lo_orderdate = d_datekey and d_year = 1993 and lo_discount between 1 and 3 and lo_quantity < 25`},
	{"q1.2", `select sum(lo_extendedprice*lo_discount) as revenue from lineorder, dates where lo_orderdate = d_datekey and d_yearmonthnum = 199401 and lo_discount between 4 and 6 and lo_quantity between 26 and 35`},
	{"q1.3", `select sum(lo_extendedprice*lo_discount) as revenue from lineorder, dates where lo_orderdate = d_datekey and d_weeknuminyear = 6 and d_year = 1994 and lo_discount between 5 and 7 and lo_quantity between 26 and 35`},
	{"q2.1", `select sum(lo_revenue), d_year, p_brand1 from lineorder, dates, part, supplier where lo_orderdate = d_datekey and lo_partkey = p_partkey and lo_suppkey = s_suppkey and p_category = 'MFGR#12' and s_region = 'AMERICA' group by d_year, p_brand1 order by d_year, p_brand1`},
	{"q2.2", `select sum(lo_revenue), d_year, p_brand1 from lineorder, dates, part, supplier where lo_orderdate = d_datekey and lo_partkey = p_partkey and lo_suppkey = s_suppkey and p_brand1 between 'MFGR#2221' and 'MFGR#2228' and s_region = 'ASIA' group by d_year, p_brand1 order by d_year, p_brand1`},
	{"q2.3", `select sum(lo_revenue), d_year, p_brand1 from lineorder, dates, part, supplier where lo_orderdate = d_datekey and lo_partkey = p_partkey and lo_suppkey = s_suppkey and p_brand1 = 'MFGR#2221' and s_region = 'EUROPE' group by d_year, p_brand1 order by d_year, p_brand1`},
	{"q3.1", `select c_nation, s_nation, d_year, sum(lo_revenue) as revenue from customer, lineorder, supplier, dates where lo_custkey = c_custkey and lo_suppkey = s_suppkey and lo_orderdate = d_datekey and c_region = 'ASIA' and s_region = 'ASIA' and d_year >= 1992 and d_year <= 1997 group by c_nation, s_nation, d_year order by d_year asc, revenue desc`},
	{"q3.2", `select c_city, s_city, d_year, sum(lo_revenue) as revenue from customer, lineorder, supplier, dates where lo_custkey = c_custkey and lo_suppkey = s_suppkey and lo_orderdate = d_datekey and c_nation = 'UNITED STATES' and s_nation = 'UNITED STATES' and d_year >= 1992 and d_year <= 1997 group by c_city, s_city, d_year order by d_year asc, revenue desc`},
	{"q3.3", `select c_city, s_city, d_year, sum(lo_revenue) as revenue from customer, lineorder, supplier, dates where lo_custkey = c_custkey and lo_suppkey = s_suppkey and lo_orderdate = d_datekey and (c_city='UNITED KI1' or c_city='UNITED KI5') and (s_city='UNITED KI1' or s_city='UNITED KI5') and d_year >= 1992 and d_year <= 1997 group by c_city, s_city, d_year order by d_year asc, revenue desc`},
	{"q3.4", `select c_city, s_city, d_year, sum(lo_revenue) as revenue from customer, lineorder, supplier, dates where lo_custkey = c_custkey and lo_suppkey = s_suppkey and lo_orderdate = d_datekey and (c_city='UNITED KI1' or c_city='UNITED KI5') and (s_city='UNITED KI1' or s_city='UNITED KI5') and d_yearmonth = 'Dec1997' group by c_city, s_city, d_year order by d_year asc, revenue desc`},
	{"q4.1", `select d_year, c_nation, sum(lo_revenue - lo_supplycost) as profit from dates, customer, supplier, part, lineorder where lo_custkey = c_custkey and lo_suppkey = s_suppkey and lo_partkey = p_partkey and lo_orderdate = d_datekey and c_region = 'AMERICA' and s_region = 'AMERICA' and (p_mfgr = 'MFGR#1' or p_mfgr = 'MFGR#2') group by d_year, c_nation order by d_year, c_nation`},
	{"q4.2", `select d_year, s_nation, p_category, sum(lo_revenue - lo_supplycost) as profit from dates, customer, supplier, part, lineorder where lo_custkey = c_custkey and lo_suppkey = s_suppkey and lo_partkey = p_partkey and lo_orderdate = d_datekey and c_region = 'AMERICA' and s_region = 'AMERICA' and (d_year = 1997 or d_year = 1998) and (p_mfgr = 'MFGR#1' or p_mfgr = 'MFGR#2') group by d_year, s_nation, p_category order by d_year, s_nation, p_category`},
	{"q4.3", `select d_year, s_city, p_brand1, sum(lo_revenue - lo_supplycost) as profit from dates, customer, supplier, part, lineorder where lo_custkey = c_custkey and lo_suppkey = s_suppkey and lo_partkey = p_partkey and lo_orderdate = d_datekey and c_region = 'AMERICA' and s_nation = 'UNITED STATES' and (d_year = 1997 or d_year = 1998) and p_category = 'MFGR#14' group by d_year, s_city, p_brand1 order by d_year, s_city, p_brand1`},
}
