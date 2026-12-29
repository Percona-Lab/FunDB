package main

import (
	"encoding/csv"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
)

// TPC-DS comes from other projects: bench/tpcds.sh fetches queries and has
// DuckDB generate the data.

// dsKeys are the primary keys, which the specification asks for.
var dsKeys = map[string]string{
	"store_sales": "ss_item_sk, ss_ticket_number", "store_returns": "sr_item_sk, sr_ticket_number", "catalog_sales": "cs_item_sk, cs_order_number",
	"catalog_returns": "cr_item_sk, cr_order_number", "web_sales": "ws_item_sk, ws_order_number", "web_returns": "wr_item_sk, wr_order_number",
	"inventory": "inv_date_sk, inv_item_sk, inv_warehouse_sk", "income_band": "ib_income_band_sk", "reason": "r_reason_sk", "ship_mode": "sm_ship_mode_sk",
	"call_center": "cc_call_center_sk", "catalog_page": "cp_catalog_page_sk", "customer": "c_customer_sk", "customer_address": "ca_address_sk",
	"customer_demographics": "cd_demo_sk", "date_dim": "d_date_sk", "household_demographics": "hd_demo_sk", "item": "i_item_sk", "promotion": "p_promo_sk",
	"store": "s_store_sk", "time_dim": "t_time_sk", "warehouse": "w_warehouse_sk", "web_page": "wp_web_page_sk", "web_site": "web_site_sk",
}

// dsIndexes are what a star schema usually has on its large tables.
var dsIndexes = map[string]string{
	"store_sales": "KEY (ss_sold_date_sk), KEY (ss_customer_sk)", "catalog_sales": "KEY (cs_sold_date_sk), KEY (cs_bill_customer_sk)",
	"web_sales": "KEY (ws_sold_date_sk), KEY (ws_bill_customer_sk)", "store_returns": "KEY (sr_returned_date_sk), KEY (sr_customer_sk)",
	"catalog_returns": "KEY (cr_returned_date_sk)", "web_returns": "KEY (wr_returned_date_sk)",
}

var createTable = regexp.MustCompile(`(?s)CREATE TABLE "?(\w+)"?\s*\((.*?)\);`)

func dsTables(dir string) (list []table, err error) {
	schema, err := os.ReadFile(filepath.Join(dir, "schema.sql"))
	if err != nil {
		return nil, err
	}
	for _, m := range createTable.FindAllStringSubmatch(string(schema), -1) {
		key := dsKeys[m[1]]
		if key == "" {
			continue
		}
		columns := strings.ReplaceAll(strings.ReplaceAll(m[2], "VARCHAR", "VARCHAR(200)"), `"`, "")
		list = append(list, table{m[1], columns + ", PRIMARY KEY (" + key + ")", dsIndexes[m[1]]})
	}
	if len(list) != len(dsKeys) {
		return nil, fmt.Errorf("%d of %d tables in schema.sql", len(list), len(dsKeys))
	}
	return list, nil
}

func dsRows(dir string, tables []table, emit func(table, row string) error) error {
	quote := strings.NewReplacer(`\`, `\\`, `'`, `''`)
	for _, t := range tables {
		f, err := os.Open(filepath.Join(dir, t.name+".csv"))
		if err != nil {
			return err
		}
		r := csv.NewReader(f)
		if _, err = r.Read(); err != nil { // names
			return err
		}
		for {
			row, err := r.Read()
			if errors.Is(err, io.EOF) {
				break
			}
			if err != nil {
				return err
			}
			for i, v := range row {
				if v == "" {
					row[i] = "NULL"
				} else {
					row[i] = "'" + quote.Replace(v) + "'"
				}
			}
			if err := emit(t.name, "("+strings.Join(row, ",")+")"); err != nil {
				return err
			}
		}
		f.Close()
	}
	return nil
}

var rollup = regexp.MustCompile(`(?is)group\s+by\s+rollup\s*\(([^()]*)\)`)

// In MySQL no space may follow the name of these functions.
var spaced = regexp.MustCompile(`(?i)\b(cast|sum|count|avg|min|max|stddev_samp)\s+\(`)

var asInt = regexp.MustCompile(`(?i)(\bas)\s+int\)`)

func dsQueries(dir string) (list []query, err error) {
	for n := 1; n <= 99; n++ {
		if n == 51 || n == 97 { // FULL OUTER JOIN
			continue
		}
		files, err := filepath.Glob(filepath.Join(dir, "queries", fmt.Sprintf("query%d*.sql", n)))
		if err != nil {
			return nil, err
		}
		files = slices.DeleteFunc(files, func(f string) bool {
			rest := strings.TrimSuffix(strings.TrimPrefix(filepath.Base(f), fmt.Sprintf("query%d", n)), ".sql")
			return rest != "" && !strings.HasPrefix(rest, "_")
		})
		for _, f := range files {
			text, err := os.ReadFile(f)
			if err != nil {
				return nil, err
			}
			name := "ds" + strings.TrimSuffix(strings.TrimPrefix(filepath.Base(f), "query"), ".sql")
			sql := rollup.ReplaceAllString(string(text), "group by $1 with rollup")
			sql = asInt.ReplaceAllString(spaced.ReplaceAllString(sql, "$1("), "$1 signed)")
			list = append(list, query{name, sql})
		}
	}
	return list, nil
}
