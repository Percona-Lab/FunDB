package main

import (
	"fmt"
	"go/ast"
	"go/parser"
	"go/token"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
)

// printStatements writes what looks like SQL in the files of a directory: all texts in
// Go tests with a space in them, the lines after "> " in FunDB's test results, and the parts between
// semicolons of scripts.
func printStatements(root string) {
	seen := map[string]bool{}
	add := func(s string) {
		if len(s) > 200<<10 || strings.Contains(s, "-- >8 --") || seen[s] {
			return
		}
		seen[s] = true
		fmt.Print(s, separator)
	}
	check(filepath.WalkDir(root, func(name string, d fs.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return err
		}
		switch filepath.Ext(name) {
		case ".go":
			if strings.HasSuffix(name, "_test.go") {
				goTexts(name, add)
			}
		case ".txt":
			b, err := os.ReadFile(name)
			check(err)
			for _, l := range strings.Split(string(b), "\n") {
				if s, ok := strings.CutPrefix(l, "> "); ok {
					add(s)
				}
			}
		case ".sql", ".test", ".inc":
			b, err := os.ReadFile(name)
			check(err)
			script(string(b), add)
		}
		return nil
	}))
}

var endOfStatement = regexp.MustCompile(`;[ \t]*(\n|$)`)

func script(s string, add func(string)) {
	for _, p := range endOfStatement.Split(s, -1) {
		// Comments and commands of the test program before the statement.
		for {
			p = strings.TrimSpace(p)
			i := strings.IndexByte(p, '\n')
			if i > 0 && (p[0] == '#' || strings.HasPrefix(p, "--") || strings.HasPrefix(p, "}")) {
				p = p[i:]
				continue
			}
			break
		}
		if p != "" && p[0] != '#' && !strings.HasPrefix(p, "--") {
			add(p)
		}
	}
}

// goTexts gives the constant texts of a Go file. Parts that are put together with + are one.
func goTexts(name string, add func(string)) {
	f, err := parser.ParseFile(token.NewFileSet(), name, nil, parser.SkipObjectResolution)
	check(err)
	var constant func(e ast.Expr) (string, bool)
	constant = func(e ast.Expr) (string, bool) {
		switch x := e.(type) {
		case *ast.BasicLit:
			if x.Kind == token.STRING {
				s, err := strconv.Unquote(x.Value)
				return s, err == nil
			}
		case *ast.BinaryExpr:
			a, ok := constant(x.X)
			b, ok2 := constant(x.Y)
			return a + b, ok && ok2 && x.Op == token.ADD
		}
		return "", false
	}
	var out []string
	ast.Inspect(f, func(n ast.Node) bool {
		if e, ok := n.(ast.Expr); ok {
			if s, ok := constant(e); ok {
				if strings.ContainsAny(s, " \t\n") {
					out = append(out, s)
				}
				return false
			}
		}
		return true
	})
	for _, s := range slices.Compact(out) {
		add(s)
	}
}
