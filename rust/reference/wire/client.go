package main

import (
	"bytes"
	"context"
	"database/sql"
	"errors"
	"fmt"
	"io"
	"strings"
	"time"

	driver "github.com/go-sql-driver/mysql"
)

// try checks the server of crates/wire/examples with Go's driver.
func try(address string) error {
	driver.RegisterReaderHandler("lines", func() io.Reader { return strings.NewReader(strings.Repeat("line\n", 1_000_000)) })
	for _, options := range []string{"", "compress=true", "tls=skip-verify", "tls=skip-verify&compress=true", "interpolateParams=true"} {
		for _, user := range []string{"sha:secret", "native:secret", "root:", "old:former"} {
			if err := tryWith(user + "@tcp(" + address + ")/db?multiStatements=true&" + options); err != nil {
				return fmt.Errorf("%s %s: %w", user, options, err)
			}
		}
	}
	for user, number := range map[string]uint16{"sha:wrong": 1045, "native:wrong": 1045, "gone:": 1045} {
		db, err := sql.Open("mysql", user+"@tcp("+address+")/")
		if err != nil {
			return err
		}
		if err := failed(db.Ping(), number); err != nil {
			return err
		}
	}
	fmt.Println("go-sql-driver: all passed")
	return nil
}

func failed(err error, number uint16) error {
	var e *driver.MySQLError
	if errors.As(err, &e) && e.Number == number {
		return nil
	}
	return fmt.Errorf("%v instead of error %d", err, number)
}

func tryWith(dsn string) error {
	db, err := sql.Open("mysql", dsn)
	if err != nil {
		return err
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	table := func(text string, args ...any) ([][]sql.NullString, error) {
		rows, err := db.Query(text, args...)
		if err != nil {
			return nil, err
		}
		defer rows.Close()
		names, err := rows.Columns()
		if err != nil {
			return nil, err
		}
		var all [][]sql.NullString
		for rows.Next() {
			row, places := make([]sql.NullString, len(names)), make([]any, len(names))
			for i := range row {
				places[i] = &row[i]
			}
			if err := rows.Scan(places...); err != nil {
				return nil, err
			}
			all = append(all, row)
		}
		return all, rows.Err()
	}
	// Both protocols give the same.
	text, err := table("types")
	if err != nil {
		return err
	}
	s, err := db.Prepare("types")
	if err != nil {
		return err
	}
	rows, err := s.Query()
	if err != nil {
		return err
	}
	for i := 0; rows.Next(); i++ {
		row, places := make([]sql.NullString, len(text[i])), make([]any, len(text[i]))
		for j := range row {
			places[j] = &row[j]
		}
		if err := rows.Scan(places...); err != nil {
			return err
		}
		for j := range row {
			// The driver writes numbers itself, without zeros before them.
			if row[j] != text[i][j] && strings.TrimLeft(text[i][j].String, "0") != row[j].String && row[j].String != "0" && j != 9 && j != 10 {
				return fmt.Errorf("row %d, column %d: %q as text, %q in binary", i, j, text[i][j].String, row[j].String)
			}
		}
	}
	if err := rows.Err(); err != nil {
		return err
	}
	s.Close()
	got := []string{text[0][15].String, text[1][15].String, text[0][12].String, text[1][7].String, text[1][20].String}
	if want := "[-838:59:59.000000 26:00:00.000001 0000-00-00 18446744073709551615 null]"; fmt.Sprint(got) != want {
		return fmt.Errorf("%v instead of %v", got, want)
	}
	if strings.Contains(dsn, "interpolate") {
		return nil
	}
	long := bytes.Repeat([]byte("x"), 20_000_000)
	all, err := table("echo ? ? ? ? ?", int64(-5), 1.5, long, nil, time.Date(2027, 1, 2, 3, 4, 5, 6000, time.UTC))
	if err != nil {
		return err
	}
	if all[0][2].String != "-5" || all[1][2].String != "1.5" || all[2][3].String != "20000000" || all[3][2].Valid || all[4][2].String != "2027-01-02 03:04:05.000006" {
		return fmt.Errorf("parameters came as %v", all)
	}
	if all, err = table("long 40000000"); err != nil || len(all[0][0].String) != 40_000_000 {
		return fmt.Errorf("a long row: %v", err)
	}
	if all, err = table("rows ?", 100_000); err != nil || len(all) != 100_000 || all[99_999][0].String != "99999" {
		return fmt.Errorf("many rows: %v", err)
	}
	r, err := db.Exec("load data local infile 'Reader::lines'")
	if err != nil {
		return err
	}
	if n, _ := r.RowsAffected(); n != 1_000_000 {
		return fmt.Errorf("%d lines", n)
	}
	_, err = db.Exec("load data local infile 'Reader::lines' part")
	if err := failed(err, 1062); err != nil {
		return err
	}
	_, err = table("fail after 1000")
	if err := failed(err, 1317); err != nil {
		return err
	}
	two, err := db.Query("rows 3; track; rows 2")
	if err != nil {
		return err
	}
	n := 0
	for more := true; more; more = two.NextResultSet() {
		for two.Next() {
			n++
		}
	}
	if err := two.Err(); err != nil || n != 5 {
		return fmt.Errorf("%d rows of several results: %v", n, err)
	}
	// Who gives up closes the connection, and the next one works.
	c, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	if _, err := db.ExecContext(c, "wait"); err == nil {
		return errors.New("it did not give up")
	}
	return db.Ping()
}
