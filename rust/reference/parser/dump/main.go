// Command dump prints what TiDB's parser makes of a list of statements, in a form
// that the Rust crate fundb-parser can print too. See README.md.
//
//	dump [flags] < statements > results
package main

import (
	"bufio"
	"bytes"
	"flag"
	"fmt"
	"hash/fnv"
	"io"
	"log"
	"os"
	"strings"

	"github.com/pingcap/tidb/pkg/parser"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/format"
	"github.com/pingcap/tidb/pkg/parser/mysql"
	_ "github.com/pingcap/tidb/pkg/parser/test_driver"
)

// separator is the line between statements.
const separator = "\n-- >8 --\n"

var (
	mode    = flag.String("mode", "", "SQL mode, as names with commas")
	maria   = flag.Bool("maria", false, "read MariaDB's statements")
	more    = flag.Bool("more", false, "read syntax of MySQL that TiDB does not support")
	nowin   = flag.Bool("nowindow", false, "window functions are not key words")
	lax     = flag.Bool("lax", false, "allow DOUBLE(10)")
	sums    = flag.Bool("sums", false, "print only a checksum for each statement, half of FNV-1a")
	extract = flag.String("extract", "", "print the statements of a file (.go, .sql, .txt or .test) or directory")
	memory  = flag.String("memory", "", "measure: bench, or the number of megabytes of an INSERT")
)

func main() {
	flag.Parse()
	switch {
	case *extract != "":
		printStatements(*extract)
		return
	case *memory != "":
		measure(*memory)
		return
	}
	in, err := io.ReadAll(os.Stdin)
	check(err)
	w := bufio.NewWriter(os.Stdout)
	defer w.Flush()
	for _, s := range strings.Split(strings.TrimSuffix(string(in), separator), separator) {
		r := result(s)
		if *sums {
			h := fnv.New64a()
			h.Write(r)
			fmt.Fprintf(w, "%08x\n", h.Sum64()>>32)
			continue
		}
		w.Write(r)
	}
}

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}

func newParser() *parser.Parser {
	p := parser.New()
	if *mode != "" {
		m, err := mysql.GetSQLMode(mysql.FormatSQLModeStr(*mode))
		check(err)
		p.SetSQLMode(m)
	}
	p.SetParserConfig(parser.ParserConfig{EnableWindowFunction: !*nowin, EnableStrictDoubleTypeCheck: !*lax})
	setMore(p)
	return p
}

// result is the text for one statement text: trees, warnings, error, restored texts and the normal form.
func result(s string) []byte {
	var b bytes.Buffer
	fmt.Fprintf(&b, "%s\n", quote(s))
	func() {
		defer func() {
			if x := recover(); x != nil {
				fmt.Fprintf(&b, " PANIC\n")
			}
		}()
		nodes, warns, err := newParser().ParseSQL(s)
		if err != nil {
			fmt.Fprintf(&b, " error %s\n", quote(err.Error()))
		}
		for _, w := range warns {
			fmt.Fprintf(&b, " warning %s\n", quote(w.Error()))
		}
		if err != nil {
			return
		}
		for _, n := range nodes {
			d := dumper{w: &b}
			b.WriteString(" ")
			d.value(reflectOf(n))
			b.WriteString("\n")
			for _, f := range flags {
				b.WriteString(" ")
				restore(&b, n, f)
			}
		}
	}()
	func() {
		defer func() {
			if x := recover(); x != nil {
				fmt.Fprintf(&b, " PANIC in digest\n")
			}
		}()
		n, d := parser.NormalizeDigest(s)
		fmt.Fprintf(&b, " normal %s %s\n", quote(n), d.String())
		fmt.Fprintf(&b, " binding %s\n", quote(parser.NormalizeForBinding(s, false)))
		fmt.Fprintf(&b, " hints %s\n", quote(parser.NormalizeKeepHint(s)))
		fmt.Fprintf(&b, " marker %s\n", quote(parser.Normalize(s, "MARKER")))
	}()
	return b.Bytes()
}

// flags are the ways to write a statement: TiDB's default, and the one that FunDB uses.
var flags = []format.RestoreFlags{
	format.DefaultRestoreFlags,
	format.RestoreStringSingleQuotes | format.RestoreStringEscapeBackslash | format.RestoreSpacesAroundBinaryOperation | format.RestoreKeyWordLowercase | format.RestoreStringWithoutDefaultCharset | format.RestoreNameBackQuotes,
}

func restore(b *bytes.Buffer, n ast.Node, f format.RestoreFlags) {
	defer func() {
		if x := recover(); x != nil {
			fmt.Fprintf(b, "PANIC in restore\n")
		}
	}()
	var out strings.Builder
	if err := n.Restore(format.NewRestoreCtx(f, &out)); err != nil {
		fmt.Fprintf(b, "error %s\n", quote(err.Error()))
		return
	}
	fmt.Fprintf(b, "%s\n", quote(out.String()))
}

// quote writes a text on one line: bytes outside of printable ASCII become \xNN.
func quote(s string) string {
	b := make([]byte, 0, len(s)+2)
	b = append(b, '"')
	for i := 0; i < len(s); i++ {
		if c := s[i]; c < ' ' || c > '~' || c == '"' || c == '\\' {
			b = fmt.Appendf(b, "\\x%02x", c)
		} else {
			b = append(b, c)
		}
	}
	return string(append(b, '"'))
}
