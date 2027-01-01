package main

import (
	"context"
	"encoding/json"
	"fmt"
	"math"
	"regexp"
	"strings"
)

// nothing is found where the text of an expression is missing.
var nothing = regexp.MustCompile(`[(,=] *[,)]|\(\?|\? *\)|: $`)

// noTexts are what may look like it.
var noTexts = regexp.MustCompile(`'[^']*'|"[^"]*"|\w+\(\)|over \(\)`)

// explained checks that a plan is shown in all formats for a statement that worked, and that
// it has as many rows as the statement. It returns what is wrong.
func (s server) explained(q string, a answer, changes bool) string {
	text := func(how string) (out []string, err error) {
		r, err := s.c.QueryContext(context.Background(), how+" "+q)
		if err != nil {
			return nil, fmt.Errorf("%s: %w", how, err)
		}
		defer r.Close()
		names, _ := r.Columns()
		for r.Next() {
			values, to := make([]*string, len(names)), make([]any, len(names))
			for i := range to {
				to[i] = &values[i]
			}
			if err := r.Scan(to...); err != nil {
				return nil, fmt.Errorf("%s: %w", how, err)
			}
			if len(names) == 1 {
				out = append(out, *values[0])
			} else if values[1] == nil || values[2] == nil && values[11] == nil {
				return nil, fmt.Errorf("%s: a line without a table", how)
			}
		}
		return out, r.Err()
	}
	if _, err := text("EXPLAIN FORMAT=TRADITIONAL"); err != nil {
		return err.Error()
	}
	tree, err := text("EXPLAIN FORMAT=TREE")
	if err != nil {
		return err.Error()
	}
	for _, l := range strings.Split(tree[0], "\n") {
		if nothing.MatchString(noTexts.ReplaceAllString(l, "x")) {
			return "no text of an expression in " + l
		}
	}
	measured, err := text("EXPLAIN ANALYZE FORMAT=JSON")
	if err != nil {
		return err.Error()
	}
	var plan struct {
		Plan struct {
			Rows  float64 `json:"actual_rows"`
			Loops float64 `json:"actual_loops"`
		} `json:"query_plan"`
	}
	if err := json.Unmarshal([]byte(measured[0]), &plan); err != nil {
		return err.Error()
	}
	if rows := math.Round(plan.Plan.Rows * plan.Plan.Loops); !changes && int(rows) != len(a.rows) {
		return fmt.Sprintf("the plan has %v rows, the query %d", rows, len(a.rows))
	}
	return ""
}
