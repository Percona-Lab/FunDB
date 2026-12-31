package sql

import (
	"encoding/json"
	"math/rand/v2"
	"strings"
	"testing"

	"github.com/Percona-Lab/FunDB/internal/store"
)

var documents = []string{
	`{"a": [1, -2.50, 3e2, true, null], "b": {"c": "x\"y\\z", "a": 18446744073709551615}, "": "é\u00e9\ud83d\ude00"}`,
	`[[], {}, "", 0, -0.0, 1.0, 100000000000000000000, [[[1]]]]`, `"text"`, ` 12.75 `, "null",
}

// TestMariaDocuments checks that documents stay as they were written, and what is said about broken ones.
func TestMariaDocuments(t *testing.T) {
	for _, s := range documents {
		n, fault := parseNode(s)
		if fault != nil {
			t.Errorf("%s: %+v", s, *fault)
			continue
		}
		if got := n.raw; got != strings.TrimSpace(s) {
			t.Errorf("%s became %s", s, got)
		}
		for _, text := range []string{n.loose(), string(n.append(nil, jsonCompact, 0)), string(n.normal(nil))} {
			if !json.Valid([]byte(text)) || faultOf(text) != nil {
				t.Errorf("%s became %s, which is no document", s, text)
			}
		}
	}
	for s, want := range map[string]jsonFault{
		`{"a":`: {jsonEnds, 5}, `[1, x]`: {jsonSyntax, 5}, `[1] 2`: {jsonSyntax, 5}, "": {jsonEnds, 0}, "[\x01]": {jsonDisallowed, 2},
	} {
		if got := faultOf(s); got == nil || *got != want {
			t.Errorf("%q: %+v instead of %+v", s, got, want)
		}
	}
	for in, want := range map[string]string{"100": "1.0E2", "-0.0125": "-1.25E-2", "0.0": "0.0E0", "12.5e3": "1.25E4"} {
		if got := normalNumber(in); got != want {
			t.Errorf("%s: %s instead of %s", in, got, want)
		}
	}
}

// TestBrokenDocuments changes documents and paths at random: both parsers must
// agree with encoding/json on most of what is valid, and never fail otherwise.
func TestBrokenDocuments(t *testing.T) {
	r := rand.New(rand.NewPCG(1, 2))
	paths := []string{"$.a[1]", `$."b".c`, "$**.a", "$[last-1]", "$[0 to last]", "$.*[*]"}
	mutated := func(s string) string {
		b := []byte(s)
		for range 1 + r.IntN(2) {
			switch i := r.IntN(len(b)); r.IntN(3) {
			case 0:
				b = append(b[:i:i], b[i+1:]...)
			case 1:
				b[i] = `{}[]",:0e.-\ $*`[r.IntN(15)]
			default:
				b = b[:i]
			}
			if len(b) == 0 {
				return " "
			}
		}
		return string(b)
	}
	for range 100000 {
		s := mutated(documents[r.IntN(len(documents))])
		valid := json.Valid([]byte(s))
		if strings.Contains(s, `\ud`) != strings.Contains(s, `\ud83d\ude`) || strings.Contains(s, `\ude`) != strings.Contains(s, `\ud83d\ude`) {
			continue // half of a pair, which is an error in databases only
		}
		v, wrong := parseJSON(s)
		if valid != (wrong == nil) && !(valid && strings.HasPrefix(wrong.text, "Number too big")) {
			t.Errorf("%q: valid is %v, but the parser of MySQL says %v", s, valid, wrong)
		}
		n, fault := parseNode(s)
		if (fault == nil) != (faultOf(s) == nil) || valid && fault != nil {
			t.Errorf("%q: valid is %v, but the parser of MariaDB says %+v", s, valid, fault)
		}
		path := paths[r.IntN(len(paths))]
		if r.IntN(2) == 0 {
			path = mutated(path)
		}
		if legs, err := parseJSONPath(path); err == nil && wrong == nil {
			jsonFind(v, legs, func(any) {})
			jsonPaths(v, legs, "$", true, func(any, string) {})
			if !wildPath(legs) && len(legs) > 0 {
				jsonRemove(v, legs)
			}
		}
		if legs, bad := parseNodePath(path); bad == nil && fault == nil {
			n.find(legs, func(*jsonNode) bool { return true })
		}
	}
}

// TestDecimalsInDocuments checks which numbers in stored documents are decimals.
func TestDecimalsInDocuments(t *testing.T) {
	for s, want := range map[string]store.Kind{"1.50": store.Decimal, "1.5": store.Float, "1.0": store.Float, "10": store.Int, "1e100": store.Float, "0.12345678901234567890123": store.Decimal} {
		v, _ := (&jsonParser{s: s, normal: true}).document()
		if got := jsonNumeric(v).K; got != want {
			t.Errorf("%s: kind %v instead of %v", s, got, want)
		}
		if got := jsonValue(v).String(); got != s {
			t.Errorf("%s became %s", s, got)
		}
	}
}

func TestJSONSchema(t *testing.T) {
	for _, x := range []struct {
		schema, doc, keyword string
	}{
		{`{"type":"object","required":["a"]}`, `{"a":1}`, ""},
		{`{"type":"object","required":["a"]}`, `{"b":1}`, "required"},
		{`{"properties":{"a":{"type":"integer","maximum":5}}}`, `{"a":7}`, "maximum"},
		{`{"items":{"enum":[1,2]}}`, `[1,3]`, "enum"},
		{`{"definitions":{"s":{"type":"string"}},"items":{"$ref":"#/definitions/s"}}`, `["x",1]`, "type"},
		{`{"minLength":2}`, `"é"`, "minLength"},
	} {
		schema, _ := parseJSON(x.schema)
		doc, _ := parseJSON(x.doc)
		c := &schemaCheck{root: schema}
		f := c.check(schema, doc, "#", "#")
		if (f != nil) != (x.keyword != "") || f != nil && !strings.Contains(f.reason(), x.keyword) {
			t.Errorf("%s with %s: %+v", x.schema, x.doc, f)
		}
	}
}

func TestTooNested(t *testing.T) {
	for n := 98; n < 104; n++ {
		for _, s := range []string{strings.Repeat("[", n) + strings.Repeat("]", n), strings.Repeat(`{"[\"{": `, n) + "1" + strings.Repeat("}", n)} {
			_, wrong := parseJSON(s)
			if got := tooNested(s); got != (n > maxJSONDepth) || got != (wrong != nil) {
				t.Errorf("%d levels: %v, %v", n, got, wrong)
			}
		}
	}
}
