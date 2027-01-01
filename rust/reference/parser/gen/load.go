// Command gen makes the generated parts of the Rust crate fundb-parser from
// TiDB's parser: tables, tokens, syntax tree types, actions and Restore.
package main

import (
	"fmt"
	"go/ast"
	"go/importer"
	"go/parser"
	"go/token"
	"go/types"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
)

const base = "github.com/pingcap/tidb/pkg/parser"

// pkg is one loaded Go package with its syntax.
type pkg struct {
	path  string
	files []*ast.File
	types *types.Package
}

// world has all packages with syntax, and what the checker found.
type world struct {
	fset  *token.FileSet
	info  *types.Info
	pkgs  map[string]*pkg
	std   types.Importer
	dir   string
	funcs map[*types.Func]*ast.FuncDecl
}

func (w *world) Import(path string) (*types.Package, error) {
	if !strings.HasPrefix(path, base) {
		return w.std.Import(path)
	}
	if p := w.pkgs[path]; p != nil {
		return p.types, nil
	}
	p := w.load(path)
	return p.types, nil
}

func (w *world) load(path string) *pkg {
	p := &pkg{path: path}
	dir := filepath.Join(w.dir, strings.TrimPrefix(path, base))
	names, err := filepath.Glob(filepath.Join(dir, "*.go"))
	check(err)
	sort.Strings(names)
	for _, n := range names {
		if strings.HasSuffix(n, "_test.go") {
			continue
		}
		f, err := parser.ParseFile(w.fset, n, nil, parser.ParseComments|parser.SkipObjectResolution)
		check(err)
		p.files = append(p.files, f)
	}
	conf := types.Config{Importer: w, Error: func(err error) { log.Println(err) }}
	p.types, err = conf.Check(path, w.fset, p.files, w.info)
	check(err)
	w.pkgs[path] = p
	for _, f := range p.files {
		for _, d := range f.Decls {
			if fd, ok := d.(*ast.FuncDecl); ok {
				w.funcs[w.info.Defs[fd.Name].(*types.Func)] = fd
			}
		}
	}
	return p
}

func loadWorld() *world {
	out, err := exec.Command("go", "list", "-m", "-f", "{{.Dir}}", base).Output()
	check(err)
	w := &world{
		fset: token.NewFileSet(),
		info: &types.Info{
			Types: map[ast.Expr]types.TypeAndValue{}, Defs: map[*ast.Ident]types.Object{}, Uses: map[*ast.Ident]types.Object{},
			Selections: map[*ast.SelectorExpr]*types.Selection{}, Implicits: map[ast.Node]types.Object{},
		},
		pkgs:  map[string]*pkg{},
		dir:   changed(strings.TrimSpace(string(out))),
		funcs: map[*types.Func]*ast.FuncDecl{},
	}
	w.std = importer.ForCompiler(w.fset, "source", nil)
	_, err = w.Import(base)
	check(err)
	_, err = w.Import(base + "/test_driver")
	check(err)
	return w
}

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}

func (w *world) at(n ast.Node) string {
	p := w.fset.Position(n.Pos())
	return fmt.Sprintf("%s:%d", filepath.Base(p.Filename), p.Line)
}

func write(name, text string) {
	check(os.WriteFile(name, []byte(text), 0o644))
}

func readFile(name string) string {
	b, err := os.ReadFile(name)
	check(err)
	return string(b)
}
