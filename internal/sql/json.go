package sql

import (
	"bytes"
	"cmp"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"unicode/utf16"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// A JSON value is kept as text in MySQL's normal form: the keys of objects are
// unique and sorted by length, then by bytes, with one space after ':' and ','.
// To work with it, it is parsed into nil, bool, int64, uint64, float64, string,
// store.Value (a decimal), []any or jsonObject.
type jsonObject []jsonMember

type jsonMember struct {
	key string
	val any
}

func compareKeys(a, b string) int { return cmp.Or(cmp.Compare(len(a), len(b)), strings.Compare(a, b)) }

func (o jsonObject) find(key string) (int, bool) {
	return slices.BinarySearchFunc(o, key, func(m jsonMember, k string) int { return compareKeys(m.key, k) })
}

// with returns o with a member added or replaced. It does not change o.
func (o jsonObject) with(key string, val any) jsonObject {
	i, found := o.find(key)
	if found {
		o = slices.Clone(o)
		o[i].val = val
		return o
	}
	return slices.Insert(slices.Clip(o), i, jsonMember{key, val})
}

// gathered makes an object of members in any order, of which the last one with a key counts.
func gathered(list []jsonMember) jsonObject {
	slices.SortStableFunc(list, func(a, b jsonMember) int { return compareKeys(a.key, b.key) })
	out := list[:0]
	for _, m := range list {
		if n := len(out); n > 0 && out[n-1].key == m.key {
			out[n-1].val = m.val
			continue
		}
		out = append(out, m)
	}
	return out
}

const (
	maxJSONDepth = 100
	tooDeep      = "The JSON document exceeds the maximum depth."
)

type jsonError struct {
	text string
	at   int
}

type jsonParser struct {
	s      string
	at     int
	normal bool // s is in normal form, where decimals can be told from floating-point numbers
	err    *jsonError
}

func parseJSON(s string) (any, *jsonError) { return (&jsonParser{s: s}).document() }

func (p *jsonParser) document() (any, *jsonError) {
	s := p.s
	p.space()
	if p.at == len(s) {
		return nil, &jsonError{"The document is empty.", p.at}
	}
	v := p.value(1)
	p.space()
	if p.err == nil && p.at < len(s) {
		p.fail("The document root must not be followed by other values.")
	}
	return v, p.err
}

func (p *jsonParser) fail(text string) any {
	if p.err == nil {
		p.err = &jsonError{text, p.at}
	}
	return nil
}

func (p *jsonParser) space() {
	for p.at < len(p.s) && strings.IndexByte(" \t\r\n", p.s[p.at]) >= 0 {
		p.at++
	}
}

func (p *jsonParser) next(c byte) bool {
	p.space()
	if p.at < len(p.s) && p.s[p.at] == c {
		p.at++
		return true
	}
	return false
}

func (p *jsonParser) value(depth int) any {
	p.space()
	if p.at == len(p.s) {
		return p.fail("Invalid value.")
	}
	switch c := p.s[p.at]; {
	case depth > maxJSONDepth && (c == '{' || c == '['):
		return p.fail(tooDeep)
	case c == '{':
		p.at++
		o := jsonObject{}
		if p.next('}') {
			return o
		}
		for p.err == nil {
			p.space()
			if p.at == len(p.s) || p.s[p.at] != '"' {
				return p.fail("Missing a name for object member.")
			}
			key := p.text()
			if p.err == nil && !p.next(':') {
				return p.fail("Missing a colon after a name of object member.")
			}
			val := p.value(depth + 1)
			o = append(o, jsonMember{key: key, val: val}) // sorted below
			if p.err != nil || p.next(',') {
				continue
			}
			if !p.next('}') {
				return p.fail("Missing a comma or '}' after an object member.")
			}
			return normalObject(o)
		}
	case c == '[':
		p.at++
		a := []any{}
		if p.next(']') {
			return a
		}
		for p.err == nil {
			a = append(a, p.value(depth+1))
			if p.err != nil || p.next(',') {
				continue
			}
			if !p.next(']') {
				return p.fail("Missing a comma or ']' after an array element.")
			}
			return a
		}
	case c == '"':
		return p.text()
	case c == '-' || c >= '0' && c <= '9':
		return p.number()
	default:
		for word, v := range map[string]any{"true": true, "false": false, "null": nil} {
			if strings.HasPrefix(p.s[p.at:], word) {
				p.at += len(word)
				return v
			}
		}
		return p.fail("Invalid value.")
	}
	return nil
}

// tooNested tells whether a document in normal form has more levels than are allowed.
func tooNested(s string) bool {
	if len(s) <= 2*maxJSONDepth {
		return false
	}
	depth, quoted := 0, false
	for i := 0; i < len(s); i++ {
		switch c := s[i]; {
		case quoted:
			if c == '\\' {
				i++
			}
			quoted = c != '"'
		case c == '"':
			quoted = true
		case c == '[' || c == '{':
			if depth++; depth > maxJSONDepth {
				return true
			}
		case c == ']' || c == '}':
			depth--
		}
	}
	return false
}

// normalObject sorts members; the last of several with the same key counts.
func normalObject(o jsonObject) jsonObject {
	slices.SortStableFunc(o, func(a, b jsonMember) int { return compareKeys(a.key, b.key) })
	out := o[:0]
	for i, m := range o {
		if i+1 == len(o) || o[i+1].key != m.key {
			out = append(out, m)
		}
	}
	return out
}

func (p *jsonParser) number() any {
	from := p.at
	digits := func() bool {
		start := p.at
		for p.at < len(p.s) && p.s[p.at] >= '0' && p.s[p.at] <= '9' {
			p.at++
		}
		return p.at > start
	}
	if p.s[p.at] == '-' {
		p.at++
	}
	if p.at < len(p.s) && p.s[p.at] == '0' {
		p.at++
	} else if !digits() {
		return p.fail("Invalid value.")
	}
	whole := true
	if p.at < len(p.s) && p.s[p.at] == '.' {
		if p.at++; !digits() {
			return p.fail("Miss fraction part in number.")
		}
		whole = false
	}
	if p.at < len(p.s) && p.s[p.at]|0x20 == 'e' {
		if p.at++; p.at < len(p.s) && (p.s[p.at] == '+' || p.s[p.at] == '-') {
			p.at++
		}
		if !digits() {
			return p.fail("Miss exponent in number.")
		}
		whole = false
	}
	text := p.s[from:p.at]
	if whole {
		if n, err := strconv.ParseInt(text, 10, 64); err == nil {
			return n
		}
		if n, err := strconv.ParseUint(text, 10, 64); err == nil {
			return n
		}
	}
	if p.normal && isDecimal(text, whole) {
		if d, ok := store.ParseDecimal(text); ok {
			return d
		}
	}
	f, err := strconv.ParseFloat(text, 64)
	if err != nil {
		return p.fail("Number too big to be stored in double.")
	}
	return f
}

// isDecimal tells whether a number in a document in normal form can only be a decimal: such as
// 1.50, as a floating-point number is written with the fewest digits.
func isDecimal(text string, whole bool) bool {
	if n := len(text); whole || n > 3 && text[n-1] == '0' && text[n-2] != '.' {
		return !strings.ContainsAny(text, "eE")
	} else if n <= 18 {
		return false
	}
	f, err := strconv.ParseFloat(text, 64)
	return err == nil && !strings.ContainsAny(text, "eE") && jsonFloatText(f) != text
}

func (p *jsonParser) text() string {
	p.at++ // the quote
	from := p.at
	for p.at < len(p.s) && p.s[p.at] != '"' && p.s[p.at] != '\\' && p.s[p.at] >= 0x20 {
		p.at++
	}
	if p.at < len(p.s) && p.s[p.at] == '"' { // nothing special in it
		s := p.s[from:p.at]
		p.at++
		return s
	}
	b := []byte(p.s[from:p.at])
	hex := func() (n uint16, ok bool) {
		if p.at+4 > len(p.s) {
			return 0, false
		}
		x, err := strconv.ParseUint(p.s[p.at:p.at+4], 16, 16)
		p.at += 4
		return uint16(x), err == nil
	}
	for p.at < len(p.s) {
		c := p.s[p.at]
		p.at++
		switch {
		case c == '"':
			return string(b)
		case c < 0x20:
			p.at--
			p.fail("Invalid encoding in string.")
			return ""
		case c != '\\':
			b = append(b, c)
			continue
		}
		if p.at == len(p.s) {
			break
		}
		c = p.s[p.at]
		p.at++
		if i := strings.IndexByte(`"\/bfnrt`, c); i >= 0 {
			b = append(b, "\"\\/\b\f\n\r\t"[i])
			continue
		}
		if c != 'u' {
			p.at -= 2
			p.fail("Invalid escape character in string.")
			return ""
		}
		n, ok := hex()
		r := rune(n)
		if ok && utf16.IsSurrogate(r) {
			var low uint16
			if ok = strings.HasPrefix(p.s[p.at:], `\u`); ok {
				p.at += 2
				low, ok = hex()
				r = utf16.DecodeRune(r, rune(low))
				ok = ok && r != utf8.RuneError
			}
			if !ok {
				p.fail("The surrogate pair in string is invalid.")
				return ""
			}
		}
		if !ok {
			p.fail("Incorrect hex digit after \\u escape in string.")
			return ""
		}
		b = utf8.AppendRune(b, r)
	}
	p.fail("Missing a closing quotation mark in string.")
	return ""
}

func appendJSONText(b []byte, s string) []byte {
	b = append(b, '"')
	for i := range len(s) {
		c := s[i]
		if at := strings.IndexByte("\"\\\b\f\n\r\t", c); at >= 0 {
			b = append(b, '\\', `"\bfnrt`[at])
		} else if c < 0x20 {
			b = fmt.Appendf(b, "\\u%04x", c)
		} else {
			b = append(b, c)
		}
	}
	return append(b, '"')
}

func jsonFloatText(f float64) string {
	s := store.FloatValue(f).String()
	if !strings.ContainsAny(s, ".e") {
		s += ".0"
	}
	return s
}

// appendJSON writes v in normal form or, if indent is not negative, as
// JSON_PRETTY does.
func appendJSON(b []byte, v any, indent int) []byte {
	line := func(b []byte, indent int) []byte {
		if indent < 0 {
			return b
		}
		return append(append(b, '\n'), strings.Repeat("  ", indent)...)
	}
	inner, comma := indent+1, ", "
	if indent < 0 {
		inner = indent
	} else {
		comma = ","
	}
	switch x := v.(type) {
	case nil:
		return append(b, "null"...)
	case bool:
		return strconv.AppendBool(b, x)
	case int64:
		return strconv.AppendInt(b, x, 10)
	case uint64:
		return strconv.AppendUint(b, x, 10)
	case float64:
		return append(b, jsonFloatText(x)...)
	case store.Value:
		return append(b, x.String()...)
	case string:
		return appendJSONText(b, x)
	case []any:
		b = append(b, '[')
		for i, e := range x {
			if i > 0 {
				b = append(b, comma...)
			}
			b = appendJSON(line(b, inner), e, inner)
		}
		if len(x) > 0 {
			b = line(b, indent)
		}
		return append(b, ']')
	case jsonObject:
		b = append(b, '{')
		for i, m := range x {
			if i > 0 {
				b = append(b, comma...)
			}
			b = append(appendJSONText(line(b, inner), m.key), ": "...)
			b = appendJSON(b, m.val, inner)
		}
		if len(x) > 0 {
			b = line(b, indent)
		}
		return append(b, '}')
	}
	panic(fmt.Sprintf("unknown JSON value %T", v))
}

// jsonValue returns a parsed document as a value.
func jsonValue(v any) store.Value {
	return store.Value{K: store.JSON, S: string(appendJSON(nil, v, -1))}
}

// jsonOf converts a value that is not NULL. Text becomes a JSON string.
func jsonOf(v store.Value) (any, error) {
	switch v.K {
	case store.JSON:
		x, e := (&jsonParser{s: v.S, normal: true}).document()
		if e != nil {
			return nil, mysql.NewError(erInvalidJSON, "Invalid JSON text: \""+e.text+"\" at position "+strconv.Itoa(e.at)+".")
		}
		return x, nil
	case store.Int:
		return v.Int(), nil
	case store.Uint:
		return v.N, nil
	case store.Float:
		return v.Float(), nil
	case store.Decimal:
		return v, nil
	case store.Bytes:
		return "base64:type15:" + inLines(v.S), nil
	case store.Datetime, store.Time:
		if v.Scale < 6 {
			v.Scale = 6
		}
	}
	return v.String(), nil
}

// jsonItem returns a value as a member of a document, where text is a string.
func jsonItem(v store.Value) (any, error) {
	if v.IsNull() {
		return nil, nil
	}
	return jsonOf(v)
}

// jsonNumber returns a document that is a number or boolean as a number.
func jsonNumber(v store.Value) (store.Value, bool) {
	x, err := jsonOf(v)
	if err != nil {
		return v, false
	}
	switch n := x.(type) {
	case int64:
		return store.IntValue(n), true
	case uint64:
		return store.UintValue(n), true
	case float64:
		return store.FloatValue(n), true
	case store.Value:
		return n, true
	case bool:
		return boolean(n), true
	case string:
		return toNumber(store.StringValue(n)), true
	}
	return v, false
}

func jsonRank(v any) int {
	switch v.(type) {
	case nil:
		return 0
	case int64, uint64, float64, store.Value:
		return 1
	case string:
		return 2
	case jsonObject:
		return 3
	case []any:
		return 4
	}
	return 5 // boolean
}

func jsonNumeric(v any) store.Value {
	switch n := v.(type) {
	case int64:
		return store.IntValue(n)
	case uint64:
		return store.UintValue(n)
	case float64:
		return store.FloatValue(n)
	case store.Value:
		return n
	}
	return store.Value{}
}

func compareJSON(a, b any) int {
	if c := cmp.Compare(jsonRank(a), jsonRank(b)); c != 0 {
		return c
	}
	switch x := a.(type) {
	case nil:
		return 0
	case string:
		return strings.Compare(x, b.(string))
	case bool:
		return cmp.Compare(boolean(x).N, boolean(b.(bool)).N)
	case []any:
		return slices.CompareFunc(x, b.([]any), compareJSON)
	case jsonObject:
		y := b.(jsonObject)
		return cmp.Or(cmp.Compare(len(x), len(y)), slices.CompareFunc(x, y, func(m, n jsonMember) int {
			return cmp.Or(strings.Compare(m.key, n.key), compareJSON(m.val, n.val))
		}))
	}
	m, n := jsonNumeric(a), jsonNumeric(b)
	if m.K == n.K && m.K != store.Decimal {
		c, _ := compare(m, n)
		return c
	}
	return bytes.Compare(appendNumberWeight(nil, m), appendNumberWeight(nil, n))
}

// appendNumberWeight gives numbers of all types keys in the order of their size. A
// floating-point number counts as what it is written as.
func appendNumberWeight(b []byte, v store.Value) []byte {
	text := v.String()
	if v.K == store.Float {
		text = strconv.FormatFloat(v.Float(), 'e', -1, 64)
	}
	text, negative := strings.CutPrefix(text, "-")
	mantissa, power, _ := strings.Cut(text, "e")
	exponent, _ := strconv.Atoi(power)
	whole, fraction, _ := strings.Cut(mantissa, ".")
	digits := strings.TrimLeft(whole+fraction, "0")
	exponent += len(digits) - len(fraction)
	if digits = strings.TrimRight(digits, "0"); digits == "" {
		return append(b, 2)
	}
	if !negative {
		b = append(b, 3)
	} else {
		b = append(b, 1)
	}
	from := len(b)
	b = append(append(b, byte((exponent+1<<15)>>8), byte(exponent)), digits...)
	b = append(b, 0)
	if negative {
		for i := from; i < len(b); i++ {
			b[i] = ^b[i]
		}
	}
	return b
}

func appendJSONWeight(b []byte, v store.Value) []byte {
	x, err := jsonOf(v)
	if err != nil {
		return append(b, v.S...)
	}
	var add func(x any)
	add = func(x any) {
		b = append(b, byte(jsonRank(x)+1))
		switch y := x.(type) {
		case nil:
		case string:
			b = appendByteWeight(b, y)
		case bool:
			b = append(b, byte(boolean(y).N))
		case []any:
			for _, e := range y {
				add(e)
			}
			b = append(b, 0)
		case jsonObject:
			b = appendUint64(b, uint64(len(y)))
			for _, m := range y {
				b = appendByteWeight(b, m.key)
				add(m.val)
			}
		default:
			b = appendNumberWeight(b, jsonNumeric(y))
		}
	}
	add(x)
	return b
}

// jsonLeg is a step of a path such as $.a[2].
type jsonLeg struct {
	kind     byte // '.' member, '[' cell, '*' ellipsis
	key      string
	all      bool // * for key or index
	from, to int  // indexes; from the end if negative: -1 is the last
	isRange  bool
}

func parseJSONPath(s string) ([]jsonLeg, error) {
	fail := func(at int) error {
		return mysql.NewError(erInvalidJSONPath, "Invalid JSON path expression. The error is around character position "+strconv.Itoa(at)+".")
	}
	at := 0
	space := func() {
		for at < len(s) && strings.IndexByte(" \t\r\n", s[at]) >= 0 {
			at++
		}
	}
	after := func(at int) int { return min(at+1, len(s)) } // the character itself has been read
	space()
	if at == len(s) || s[at] != '$' {
		return nil, fail(after(at))
	}
	at++
	var legs []jsonLeg
	for {
		space()
		if at == len(s) {
			break
		}
		switch s[at] {
		case '.':
			at++
			space()
			if at == len(s) {
				return nil, fail(at)
			}
			if s[at] == '*' {
				at++
				legs = append(legs, jsonLeg{kind: '.', all: true})
				continue
			}
			if s[at] == '"' {
				p := &jsonParser{s: s, at: at}
				key := p.text()
				if p.err != nil {
					for at++; at < len(s) && s[at] != '"'; at++ {
						if s[at] == '\\' {
							at++
						}
					}
					return nil, fail(after(min(at, len(s))))
				}
				at = p.at
				legs = append(legs, jsonLeg{kind: '.', key: key})
				continue
			}
			from := at
			for at < len(s) && strings.IndexByte(" \t\r\n.[*", s[at]) < 0 {
				at++
			}
			if at == from || jsonPathKey(s[from:at]) != s[from:at] {
				return nil, fail(at)
			}
			legs = append(legs, jsonLeg{kind: '.', key: s[from:at]})
		case '[':
			at++
			space()
			if at < len(s) && s[at] == '*' {
				at++
				space()
				if at == len(s) || s[at] != ']' {
					return nil, fail(after(at))
				}
				at++
				legs = append(legs, jsonLeg{kind: '[', all: true})
				continue
			}
			index := func() (n int, ok bool) {
				space()
				last := strings.HasPrefix(s[at:], "last")
				if last {
					at += 4
					behind := at
					space()
					if at == len(s) || s[at] != '-' {
						at = behind
						return -1, true
					}
					at++
					space()
				}
				from := at
				for at < len(s) && s[at] >= '0' && s[at] <= '9' {
					at++
				}
				n, err := strconv.Atoi(s[from:at])
				if last {
					n = -1 - n
				}
				if n >= 1<<32 || err != nil && at > from {
					at, err = from, strconv.ErrRange
				}
				return n, err == nil
			}
			from, ok := index()
			if !ok {
				return nil, fail(at)
			}
			leg := jsonLeg{kind: '[', from: from, to: from}
			before := at
			space()
			if at > before && strings.HasPrefix(strings.TrimRight(s[at:], " \t\r\n"), "to ") {
				at += 3
				leg.isRange = true
				if leg.to, ok = index(); !ok || leg.from >= 0 && leg.to >= 0 && leg.from > leg.to || leg.from < 0 && leg.to < 0 && leg.from > leg.to {
					return nil, fail(at)
				}
				space()
			}
			if at == len(s) || s[at] != ']' {
				return nil, fail(after(at))
			}
			at++
			legs = append(legs, leg)
		case '*':
			if !strings.HasPrefix(s[at:], "**") {
				return nil, fail(after(at + 1))
			}
			if at += 2; at < len(s) && s[at] == '*' {
				return nil, fail(at)
			}
			legs = append(legs, jsonLeg{kind: '*'})
		default:
			return nil, fail(at)
		}
	}
	if n := len(legs); n > 0 && legs[n-1].kind == '*' {
		return nil, fail(len(s))
	}
	return legs, nil
}

func wildPath(legs []jsonLeg) bool {
	return slices.ContainsFunc(legs, func(l jsonLeg) bool { return l.all || l.kind == '*' || l.isRange })
}

// index returns the position of a path's index n in an array of the given size.
func jsonIndex(n, size int) int {
	if n < 0 {
		return size + n
	}
	return n
}

// jsonFind passes to emit all values that legs lead to.
func jsonFind(v any, legs []jsonLeg, emit func(any)) {
	if len(legs) == 0 {
		emit(v)
		return
	}
	l, rest := legs[0], legs[1:]
	switch l.kind {
	case '.':
		o, _ := v.(jsonObject)
		if l.all {
			for _, m := range o {
				jsonFind(m.val, rest, emit)
			}
		} else if i, found := o.find(l.key); found {
			jsonFind(o[i].val, rest, emit)
		}
	case '[':
		a, isArray := v.([]any)
		if !isArray {
			if l.all {
				return
			}
			a = []any{v}
		}
		if l.all {
			for _, e := range a {
				jsonFind(e, rest, emit)
			}
			return
		}
		for i := max(jsonIndex(l.from, len(a)), 0); i <= min(jsonIndex(l.to, len(a)), len(a)-1); i++ {
			if l.isRange || i == jsonIndex(l.from, len(a)) {
				jsonFind(a[i], rest, emit)
			}
		}
	case '*': // which can lead to a value in more than one way
		seen := map[string]bool{}
		jsonPaths(v, legs, "", true, func(v any, at string) {
			if !seen[at] {
				seen[at] = true
				emit(v)
			}
		})
	}
}

// jsonChange returns v with change applied to what legs lead to, which do not
// have wildcards. change gets nil and false if there is no such value; if it
// returns false, nothing is changed.
func jsonChange(v any, legs []jsonLeg, change func(old any, exists bool) (any, bool)) any {
	if len(legs) == 0 {
		if n, ok := change(v, true); ok {
			return n
		}
		return v
	}
	l, rest := legs[0], legs[1:]
	if l.kind == '.' {
		o, isObject := v.(jsonObject)
		if !isObject {
			return v
		}
		if i, found := o.find(l.key); found {
			return o.with(l.key, jsonChange(o[i].val, rest, change))
		}
		if len(rest) == 0 {
			if n, ok := change(nil, false); ok {
				return o.with(l.key, n)
			}
		}
		return v
	}
	a, isArray := v.([]any)
	if !isArray {
		a = []any{v}
	}
	i := jsonIndex(l.from, len(a))
	if i >= 0 && i < len(a) {
		n := jsonChange(a[i], rest, change)
		if !isArray {
			return n
		}
		a = slices.Clone(a)
		a[i] = n
		return a
	}
	if len(rest) == 0 {
		if n, ok := change(nil, false); ok {
			if i < 0 {
				return append([]any{n}, a...)
			}
			return append(slices.Clone(a), n)
		}
	}
	return v
}

// ownElement skips the steps to the first element of v if it is not an array, which are v itself.
func ownElement(v any, legs []jsonLeg) []jsonLeg {
	for _, isArray := v.([]any); !isArray && len(legs) > 0 && legs[0].kind == '[' && jsonIndex(legs[0].from, 1) == 0; {
		legs = legs[1:]
	}
	return legs
}

func jsonRemove(v any, legs []jsonLeg) any {
	l, rest := legs[0], legs[1:]
	switch x := v.(type) {
	case jsonObject:
		if l.kind != '.' {
			if i := jsonIndex(l.from, 1); i == 0 && len(rest) > 0 {
				return jsonRemove(v, rest)
			}
			return v
		}
		i, found := x.find(l.key)
		if !found {
			return v
		}
		if rest = ownElement(x[i].val, rest); len(rest) == 0 {
			return slices.Delete(slices.Clone(x), i, i+1)
		}
		return x.with(l.key, jsonRemove(x[i].val, rest))
	case []any:
		if l.kind != '[' {
			return v
		}
		i := jsonIndex(l.from, len(x))
		if i < 0 || i >= len(x) {
			return v
		}
		x = slices.Clone(x)
		if rest = ownElement(x[i], rest); len(rest) == 0 {
			return slices.Delete(x, i, i+1)
		}
		x[i] = jsonRemove(x[i], rest)
		return x
	}
	return v
}

func jsonMerge(a, b any) any {
	x, ok1 := a.(jsonObject)
	y, ok2 := b.(jsonObject)
	if ok1 && ok2 {
		for _, m := range y {
			if i, found := x.find(m.key); found {
				x = x.with(m.key, jsonMerge(x[i].val, m.val))
			} else {
				x = x.with(m.key, m.val)
			}
		}
		return x
	}
	list := func(v any) []any {
		if l, isList := v.([]any); isList {
			return l
		}
		return []any{v}
	}
	return append(slices.Clone(list(a)), list(b)...)
}

func jsonPatch(a, b any) any {
	y, isObject := b.(jsonObject)
	if !isObject {
		return b
	}
	x, _ := a.(jsonObject)
	for _, m := range y {
		i, found := x.find(m.key)
		switch {
		case m.val == nil && found:
			x = slices.Delete(slices.Clone(x), i, i+1)
		case m.val == nil:
		case found:
			x = x.with(m.key, jsonPatch(x[i].val, m.val))
		default:
			x = x.with(m.key, jsonPatch(nil, m.val))
		}
	}
	if x == nil {
		return jsonObject{}
	}
	return x
}

func jsonContains(a, b any) bool {
	switch x := a.(type) {
	case []any:
		if y, isArray := b.([]any); isArray {
			return !slices.ContainsFunc(y, func(e any) bool {
				if _, isArray := e.([]any); isArray { // has to be in one that is an element too
					return !slices.ContainsFunc(x, func(o any) bool {
						_, isArray := o.([]any)
						return isArray && jsonContains(o, e)
					})
				}
				return !jsonContains(a, e)
			})
		}
		return slices.ContainsFunc(x, func(e any) bool { return jsonContains(e, b) })
	case jsonObject:
		y, isObject := b.(jsonObject)
		return isObject && !slices.ContainsFunc(y, func(m jsonMember) bool {
			i, found := x.find(m.key)
			return !found || !jsonContains(x[i].val, m.val)
		})
	}
	return compareJSON(a, b) == 0
}

func jsonOverlaps(a, b any) bool {
	x, ok1 := a.([]any)
	y, ok2 := b.([]any)
	if o, isObject := a.(jsonObject); isObject && !ok2 {
		p, isObject := b.(jsonObject)
		return isObject && slices.ContainsFunc(o, func(m jsonMember) bool {
			i, found := p.find(m.key)
			return found && compareJSON(m.val, p[i].val) == 0
		})
	}
	if !ok1 {
		x = []any{a}
	}
	if !ok2 {
		y = []any{b}
	}
	return slices.ContainsFunc(x, func(e any) bool {
		return slices.ContainsFunc(y, func(f any) bool { return compareJSON(e, f) == 0 })
	})
}

func jsonDepth(v any) int {
	d := 0
	switch x := v.(type) {
	case []any:
		for _, e := range x {
			d = max(d, jsonDepth(e))
		}
	case jsonObject:
		for _, m := range x {
			d = max(d, jsonDepth(m.val))
		}
	}
	return d + 1
}

func jsonTypeName(v any) string {
	switch x := v.(type) {
	case nil:
		return "NULL"
	case bool:
		return "BOOLEAN"
	case int64:
		return "INTEGER"
	case uint64:
		return "UNSIGNED INTEGER"
	case float64:
		return "DOUBLE"
	case store.Value:
		return "DECIMAL"
	case string:
		return "STRING"
	case []any:
		return "ARRAY"
	default:
		_ = x
	}
	return "OBJECT"
}

// jsonUnquote returns what ->> shows for a document.
func jsonUnquote(v any) string {
	if s, isText := v.(string); isText {
		return s
	}
	return string(appendJSON(nil, v, -1))
}
