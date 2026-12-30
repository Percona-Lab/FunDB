package sql

import (
	"fmt"
	"io"
	"strings"
	"testing"
	"testing/iotest"
)

// TestLoadReader has what MySQL 9.7 makes of the same files.
func TestLoadReader(t *testing.T) {
	plain := loadFormat{field: "\t", line: "\n", enclosed: -1, escaped: '\\'}
	csv := loadFormat{field: ",", line: "\r\n", enclosed: '"', escaped: '\\'}
	quoted := loadFormat{field: ",", line: "\n", enclosed: '"', escaped: '"'}
	marks := loadFormat{field: "<>", line: "@@@", enclosed: -1, escaped: '\\'}
	starts := loadFormat{field: "\t", line: "\n", start: "xxx", enclosed: -1, escaped: '\\'}
	same := loadFormat{field: "|", line: "|", enclosed: -1, escaped: -1}
	for _, c := range []struct {
		format     loadFormat
		width      int
		text, want string
	}{
		{plain, 2, "1\ta\n2\tb\n", "[1 a][2 b]"},
		{plain, 2, "1\ta\n2\tb", "[1 a][2 b]"},
		{plain, 2, "1\n\n2\tb\tc\n", "[1][][2 b]+"},
		{plain, 2, "1\ta\t\n2\n", "[1 a][2]"},
		{plain, 2, "", ""},
		{plain, 2, "1\t\\N\n2\tNULL\n3\t\\Nx\n", "[1 -][2 NULL][3 Nx]"},
		{plain, 1, `a\tb\nc\\d\0e\Zf\bg\rh\q` + "\n", "[a\tb\nc\\d\x00e\x1af\bg\rhq]"},
		{plain, 1, "a\\\nb\nend\\", "[a\nb][end\\]"},
		{csv, 3, "1,\"a, \"\"b\"\" c\",2\r\n\"x\r\ny\",NULL,\"NULL\"\r\n", "[1 a, \"b\" c 2][x\r\ny - NULL]"},
		{csv, 2, "a \"b\",c\r\n\"open,1\r\n2,3\r\n", "[a \"b\" c][\"open,1\r\n2,3\r\n]"},
		{csv, 2, "\"a\"b\",c\r\n", "[a\"b c]"},
		{quoted, 2, "\"a\"\"b\",\"\"\"\"\nx\"\"y,N\n", "[a\"b \"][x\"y N]"},
		{marks, 2, "a<b<>c@d@@@e<>f@@@", "[a<b c@d][e f]"},
		{starts, 2, "junk xxx1\ta\nno mark\nxxx2\tb xxx3\n", "[1 a][2 b xxx3]"},
		{same, 2, "1|a|2|b|", "[1 a][2 b]"},
	} {
		for name, r := range map[string]io.Reader{"whole": strings.NewReader(c.text), "in bytes": iotest.OneByteReader(strings.NewReader(c.text))} {
			l := newLoadReader(r, c.format, func() {})
			got := ""
			for {
				line, ok := l.read(c.width)
				if !ok {
					break
				}
				var fields []string
				for _, f := range line.fields {
					if f.null {
						f.text = "-"
					}
					fields = append(fields, f.text)
				}
				got += "[" + strings.Join(fields, " ") + "]"
				if line.extra {
					got += "+"
				}
			}
			if got != c.want {
				t.Errorf("%s, %s:\ngot  %q\nwant %q", fmt.Sprintf("%q", c.text), name, got, c.want)
			}
		}
	}
}
