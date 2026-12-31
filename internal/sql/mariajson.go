package sql

import (
	"cmp"
	"slices"
	"strconv"
	"strings"
	"unicode/utf16"
	"unicode/utf8"
)

// JSON in MariaDB is text. Functions keep the order of keys, also keys that are there
// twice, and numbers and strings the way they were written. So this file has its own
// parser, whose documents remember their text.

// jsonNode is a part of a document of MariaDB.
type jsonNode struct {
	kind  byte   // { [ " 0 (a number) t f n
	at    int    // in the text
	raw   string // the text of all of it
	keys  []string
	items []*jsonNode
}

// jsonFault is what is wrong with a document or path, as MariaDB's error numbers say.
type jsonFault struct {
	code uint16
	at   int
}

// Errors of MariaDB about JSON. Those about paths come 4 after those about documents.
const (
	jsonBroken     = 4035
	jsonDisallowed = 4036
	jsonEnds       = 4037
	jsonSyntax     = 4038
	jsonEscape     = 4039
	jsonPathEnds   = 4041
	jsonPathSyntax = 4042
	jsonNoWildcard = 4044
	jsonOneOrAll   = 4046
	jsonNoRoot     = 4051
)

type nodeParser struct {
	s     string
	at    int
	fault *jsonFault
	check bool // without making a tree
	// ignored is the node for all values then.
	ignored jsonNode
}

// faultOf tells what is wrong with a document, or returns nil.
func faultOf(s string) *jsonFault {
	p := &nodeParser{s: s, check: true}
	p.document()
	return p.fault
}

func parseNode(s string) (*jsonNode, *jsonFault) {
	p := &nodeParser{s: s}
	n := p.document()
	if p.fault != nil {
		return nil, p.fault
	}
	return n, nil
}

func (p *nodeParser) document() *jsonNode {
	n := p.value()
	if p.fault == nil {
		if c := p.next(); c != 0 || p.at < len(p.s) {
			p.wrong(c)
		}
	}
	return n
}

func (p *nodeParser) fail(code uint16, at int) {
	if p.fault == nil {
		p.fault = &jsonFault{code, at}
	}
}

// next skips spaces and returns the character there, or 0 at the end.
func (p *nodeParser) next() byte {
	for p.at < len(p.s) {
		switch c := p.s[p.at]; c {
		case ' ', '\t', '\n', '\r':
			p.at++
		default:
			return c
		}
	}
	return 0
}

// wrong is for a character that cannot be where it is.
func (p *nodeParser) wrong(c byte) {
	switch {
	case p.at >= len(p.s):
		p.fail(jsonEnds, p.at)
	case c < 0x20:
		p.fail(jsonDisallowed, p.at+1)
	case c >= 0x80:
		_, size := utf8.DecodeRuneInString(p.s[p.at:])
		p.fail(jsonSyntax, p.at+size)
	default:
		p.fail(jsonSyntax, p.at+1)
	}
}

func (p *nodeParser) value() *jsonNode {
	c := p.next()
	n := &p.ignored
	if !p.check {
		n = &jsonNode{kind: c, at: p.at}
	}
	switch {
	case c == '{':
		p.at++
		for first := true; ; first = false {
			switch c = p.next(); {
			case c == '}' && first:
				p.at++
				return p.done(n)
			case c != '"':
				p.wrong(c)
				return nil
			}
			from := p.at + 1
			if p.text(); p.fault != nil {
				if p.fault.code == jsonDisallowed {
					p.fault = &jsonFault{jsonSyntax, p.at}
				}
				return nil
			}
			key := p.s[from : p.at-1]
			if c = p.next(); c != ':' {
				if p.wrong(c); p.fault.code == jsonSyntax {
					p.fault.at = p.at
				}
				return nil
			}
			p.at++
			v := p.value()
			if p.fault != nil {
				return nil
			}
			if !p.check {
				n.keys, n.items = append(n.keys, key), append(n.items, v)
			}
			if c = p.next(); c == ',' {
				p.at++
				continue
			} else if c != '}' {
				p.wrong(c)
				return nil
			}
			p.at++
			return p.done(n)
		}
	case c == '[':
		p.at++
		if p.next() == ']' {
			p.at++
			return p.done(n)
		}
		for {
			v := p.value()
			if p.fault != nil {
				return nil
			}
			if !p.check {
				n.items = append(n.items, v)
			}
			if c = p.next(); c == ',' {
				p.at++
				continue
			} else if c != ']' {
				p.wrong(c)
				return nil
			}
			p.at++
			return p.done(n)
		}
	case c == '"':
		p.text()
	case c == '-' || c >= '0' && c <= '9':
		n.kind = '0'
		p.number()
	case c == 't':
		p.word("true")
	case c == 'f':
		p.word("false")
	case c == 'n':
		p.word("null")
	default:
		p.wrong(c)
	}
	return p.done(n)
}

func (p *nodeParser) done(n *jsonNode) *jsonNode {
	if !p.check {
		n.raw = p.s[n.at:p.at]
	}
	return n
}

func (p *nodeParser) word(w string) {
	for i := range len(w) {
		if p.at == len(p.s) {
			p.fail(jsonEnds, p.at)
			return
		} else if p.s[p.at] != w[i] {
			p.fail(jsonSyntax, p.at)
			return
		}
		p.at++
	}
}

// number knows numbers the way MariaDB does: also 1. and 1e+-5, but not 01.
func (p *nodeParser) number() {
	const (
		begin = iota
		minus
		zero
		whole
		fraction
		exponent
		digits
	)
	state := begin
	for ; ; p.at++ {
		c := byte(0)
		if p.at < len(p.s) {
			c = p.s[p.at]
		}
		digit := c >= '0' && c <= '9'
		switch {
		case state == begin && c == '-':
			state = minus
		case state <= minus && c == '0':
			state = zero
		case (state <= minus || state == whole) && digit:
			state = whole
		case state == fraction && digit, state == digits && digit:
		case (state == zero || state == whole) && c == '.':
			state = fraction
		case (state >= zero && state <= fraction) && (c == 'e' || c == 'E'):
			state = exponent
		case state == exponent && (c == '+' || c == '-'):
		case state == exponent && digit:
			state = digits
		default:
			switch {
			case c >= 0x80:
				p.fail(jsonBroken, p.at)
			case state <= minus && c != 0:
				p.fail(jsonSyntax, p.at+1)
			case state <= minus, state == exponent && strings.IndexByte(",]}", c) < 0:
				p.fail(jsonSyntax, p.at)
			}
			return
		}
	}
}

// text goes to the end of a string.
func (p *nodeParser) text() {
	for p.at++; p.at < len(p.s); p.at++ {
		switch c := p.s[p.at]; {
		case c == '"':
			p.at++
			return
		case c == '\\':
			_, size, code, at := unescapeJSON(p.s[p.at:])
			if code != 0 {
				p.fail(code, p.at+at)
				return
			}
			p.at += size - 1
		case c < 0x20:
			p.fail(jsonDisallowed, p.at+1)
			return
		}
	}
	p.fail(jsonEnds, p.at)
}

// unescapeJSON returns the character that s, which begins with a backslash, stands for.
func unescapeJSON(s string) (r rune, size int, code uint16, at int) {
	if len(s) < 2 {
		return 0, 0, jsonEnds, len(s)
	}
	switch c := s[1]; {
	case c == 'u':
		n, ok := 0, 0
		hex := func(from int) bool {
			n = 0
			for ok = from; ok < from+4; ok++ {
				d := -1
				if ok < len(s) {
					d = strings.IndexByte("0123456789abcdef", s[ok]|0x20)
				}
				if d < 0 || s[ok] < '0' {
					return false
				}
				n = n<<4 | d
			}
			return true
		}
		if !hex(2) {
			if ok >= len(s) {
				return 0, 0, jsonEnds, len(s)
			}
			return 0, 0, jsonSyntax, ok
		}
		r = rune(n)
		if !utf16.IsSurrogate(r) {
			return r, 6, 0, 0
		}
		if r >= 0xdc00 {
			return 0, 0, jsonBroken, 6
		}
		if len(s) < 8 || s[6] != '\\' || s[7] != 'u' {
			return 0, 0, jsonSyntax, 6
		}
		if !hex(8) {
			if ok >= len(s) {
				return 0, 0, jsonEnds, len(s)
			}
			return 0, 0, jsonSyntax, ok
		}
		if r = utf16.DecodeRune(r, rune(n)); r == utf8.RuneError {
			return 0, 0, jsonBroken, 12
		}
		return r, 12, 0, 0
	case c < 0x20:
		return 0, 0, jsonEscape, 1
	case c >= 0x80:
		r, size = utf8.DecodeRuneInString(s[1:])
		return r, 1 + size, 0, 0
	default:
		if i := strings.IndexByte("bfnrt", c); i >= 0 {
			c = "\b\f\n\r\t"[i]
		}
		return rune(c), 2, 0, 0
	}
}

// unescaped returns the text that a string without its quotes stands for.
func unescaped(s string) string {
	if strings.IndexByte(s, '\\') < 0 {
		return s
	}
	b := make([]byte, 0, len(s))
	for i := 0; i < len(s); {
		if s[i] != '\\' {
			b = append(b, s[i])
			i++
			continue
		}
		r, size, code, _ := unescapeJSON(s[i:])
		if code != 0 {
			break
		}
		b = utf8.AppendRune(b, r)
		i += size
	}
	return string(b)
}

func (n *jsonNode) scalar() bool { return n.kind != '{' && n.kind != '[' }

// text returns a scalar as text: a string without quotes and escapes.
func (n *jsonNode) text() string {
	if n.kind == '"' {
		return unescaped(n.raw[1 : len(n.raw)-1])
	}
	return n.raw
}

// Ways to write documents.
const (
	jsonLoose    = -1 // a space after : and ,
	jsonCompact  = -2
	mostTabs     = 20 // spaces per level in JSON_DETAILED
	jsonTabWidth = 4
)

// append writes n on several lines if tab is not negative.
func (n *jsonNode) append(b []byte, tab, level int) []byte {
	if n.scalar() {
		return append(b, n.raw...)
	}
	short := n.kind == '[' && len(n.items) == 1 && n.items[0].scalar()
	line := func(level int) {
		if tab >= 0 && !short {
			b = append(b, '\n')
			for range tab * level {
				b = append(b, ' ')
			}
		}
	}
	b = append(b, n.kind)
	for i, v := range n.items {
		if i > 0 {
			if b = append(b, ','); tab == jsonLoose {
				b = append(b, ' ')
			}
		}
		line(level + 1)
		if n.kind == '{' {
			b = append(append(append(b, '"'), n.keys[i]...), '"', ':')
			if tab != jsonCompact {
				b = append(b, ' ')
			}
			if !v.scalar() {
				line(level + 1)
			}
		}
		b = v.append(b, tab, level+1)
	}
	if len(n.items) > 0 || n.kind == '{' {
		line(level)
	}
	return append(b, n.kind+2)
}

func (n *jsonNode) loose() string { return string(n.append(nil, jsonLoose, 0)) }

// normal writes n so that documents that say the same are the same: keys in order,
// numbers with an exponent.
func (n *jsonNode) normal(b []byte) []byte {
	switch n.kind {
	case '{':
		order := make([]int, len(n.keys))
		for i := range order {
			order[i] = i
		}
		b = append(b, '{')
		if hasRepeats(n.keys) { // sorted by what they say as well
			said := make([]string, len(n.items))
			for i, v := range n.items {
				said[i] = string(v.normal(nil))
			}
			slices.SortStableFunc(order, func(x, y int) int {
				a, b := n.items[x], n.items[y]
				const kinds = "{[\"0tfn"
				return cmp.Or(cmp.Compare(n.keys[x], n.keys[y]), strings.IndexByte(kinds, a.kind)-strings.IndexByte(kinds, b.kind),
					len(a.items)-len(b.items), cmp.Compare(said[x], said[y]))
			})
		} else {
			slices.SortStableFunc(order, func(x, y int) int { return cmp.Compare(n.keys[x], n.keys[y]) })
		}
		for i, at := range order {
			if i > 0 {
				b = append(b, ',')
			}
			b = append(appendJSONText(b, unescaped(n.keys[at])), ':')
			b = n.items[at].normal(b)
		}
		return append(b, '}')
	case '[':
		b = append(b, '[')
		for i, v := range n.items {
			if i > 0 {
				b = append(b, ',')
			}
			b = v.normal(b)
		}
		return append(b, ']')
	case '"':
		return appendJSONText(b, n.text())
	case '0':
		return append(b, normalNumber(n.raw)...)
	}
	return append(b, n.raw...)
}

// keyIndex finds a key, which may be written with escapes.
func keyIndex(keys []string, k string) int {
	if i := slices.Index(keys, k); i >= 0 {
		return i
	}
	k = unescaped(k)
	return slices.IndexFunc(keys, func(s string) bool { return s == k || strings.Contains(s, `\`) && unescaped(s) == k })
}

// unique tells whether no object in n has a key twice.
func (n *jsonNode) unique() bool {
	for i, k := range n.keys {
		if keyIndex(n.keys, k) < i {
			return false
		}
	}
	return !slices.ContainsFunc(n.items, func(x *jsonNode) bool { return !x.unique() })
}

func hasRepeats(list []string) bool {
	seen := make(map[string]bool, len(list))
	for _, s := range list {
		if seen[s] {
			return true
		}
		seen[s] = true
	}
	return false
}

// normalNumber writes a number as 1.25E2.
func normalNumber(s string) string {
	s, negative := strings.CutPrefix(s, "-")
	mantissa, exponent := s, 0
	if i := strings.IndexAny(s, "eE"); i >= 0 {
		mantissa = s[:i]
		exponent, _ = strconv.Atoi(strings.TrimLeft(s[i+1:], "+"))
	}
	whole, fraction, _ := strings.Cut(mantissa, ".")
	digits := whole + fraction
	exponent += len(whole) - 1
	for len(digits) > 0 && digits[0] == '0' {
		digits = digits[1:]
		exponent--
	}
	digits = strings.TrimRight(digits, "0")
	if digits == "" {
		return "0.0E0"
	}
	out := digits[:1] + "." + cmp.Or(digits[1:], "0") + "E" + strconv.Itoa(exponent)
	if negative {
		return "-" + out
	}
	return out
}

func (n *jsonNode) number() float64 {
	f, _ := strconv.ParseFloat(n.raw, 64)
	return f
}

// equalScalars compares scalars of the same kind.
func equalScalars(a, b *jsonNode) bool {
	switch {
	case a.kind != b.kind:
		return false
	case a.kind == '0':
		return a.raw == b.raw || a.number() == b.number()
	case a.kind == '"':
		return a.raw == b.raw || a.text() == b.text()
	}
	return true
}

// parseNodePath reads a path the way MariaDB does.
func parseNodePath(s string) ([]jsonLeg, *jsonFault) {
	at := 0
	fail := func(at int) ([]jsonLeg, *jsonFault) {
		return nil, &jsonFault{jsonPathSyntax, at + 1}
	}
	ends := func() ([]jsonLeg, *jsonFault) { return nil, &jsonFault{jsonPathEnds, len(s)} }
	peek := func() byte {
		if at < len(s) {
			return s[at]
		}
		return 0
	}
	space := func() {
		for c := peek(); c == ' ' || c == '\t' || c == '\n' || c == '\r'; c = peek() {
			at++
		}
	}
	space()
	// word goes past w if its first letter is there, and tells whether all of it is.
	word := func(w string) bool {
		for i := range len(w) {
			if peek() != w[i] {
				return false
			}
			at++
		}
		return true
	}
	for _, mode := range []string{"lax", "strict"} {
		if peek() == 'l' && mode == "lax" || strings.HasPrefix(s[at:], mode) {
			if !word(mode) || peek() != ' ' {
				if at == len(s) {
					return ends()
				}
				return fail(at)
			}
			space()
		}
	}
	if at == len(s) {
		return ends()
	}
	if s[at] != '$' {
		return fail(at)
	}
	at++
	var legs []jsonLeg
	for at < len(s) {
		if s[at] == '*' {
			if n := len(legs); n > 0 && legs[n-1].kind == '.' && legs[n-1].all {
				return fail(at)
			}
			if at++; peek() != '*' {
				return fail(at)
			}
			at++
			if c := peek(); c == '*' {
				return fail(at + 1)
			} else if c != '.' && c != '[' {
				return fail(at)
			}
			legs = append(legs, jsonLeg{kind: '*'})
		}
		switch s[at] {
		case '.':
			at++
			switch c := peek(); {
			case at == len(s):
				return ends()
			case c == '*':
				at++
				legs = append(legs, jsonLeg{kind: '.', all: true})
			case c == '"':
				from := at + 1
				for at++; peek() != '"'; at++ {
					if at >= len(s) {
						return ends()
					}
					if s[at] == '\\' {
						at++
					}
				}
				legs = append(legs, jsonLeg{kind: '.', key: s[from:at]})
				at++
			case strings.IndexByte(".[\\", c) >= 0:
				return fail(at)
			default:
				from := at
				for at++; at < len(s) && s[at] != '.' && s[at] != '['; at++ {
					if s[at] == '*' {
						if at+1 < len(s) && s[at+1] == '*' {
							break
						}
						return fail(at + 1)
					}
				}
				if s[at-1] == '\\' && at == len(s) {
					return ends()
				}
				legs = append(legs, jsonLeg{kind: '.', key: s[from:at]})
			}
		case '[':
			at++
			space()
			if peek() == '*' {
				at++
				legs = append(legs, jsonLeg{kind: '[', all: true})
			} else {
				index := func() (n int, wrong bool) {
					if peek() == 'l' {
						if !word("last") {
							return 0, true
						}
						if peek() != '-' {
							return -1, false
						}
						at++
						n = -1
					} else if peek() == '-' {
						at++
						n = 0
						from := at
						for c := peek(); c >= '0' && c <= '9'; c = peek() {
							at++
						}
						m, err := strconv.Atoi(s[from:at])
						return -m, err != nil
					} else {
						n = 1
					}
					from := at
					if peek() == '0' && at+1 < len(s) && s[at+1] >= '0' && s[at+1] <= '9' {
						at++
						return 0, true
					}
					for c := peek(); c >= '0' && c <= '9'; c = peek() {
						at++
					}
					m, err := strconv.Atoi(s[from:at])
					if n < 0 {
						m = -1 - m
					}
					return m, err != nil
				}
				from, wrong := index()
				if at == len(s) && strings.HasSuffix(s, "last") {
					return fail(at)
				}
				if wrong {
					if at == len(s) {
						return ends()
					}
					return fail(at)
				}
				leg := jsonLeg{kind: '[', from: from, to: from}
				before := at
				space()
				if at > before && strings.HasPrefix(s[at:], "to") {
					at += 2
					space()
					leg.isRange, leg.to = true, 0
					if peek() != ']' {
						leg.to, wrong = index()
					}
					if at == len(s) && !strings.HasSuffix(s, "last") {
						return ends()
					} else if wrong || at == len(s) {
						return fail(at)
					}
				}
				legs = append(legs, leg)
			}
			space()
			if at == len(s) {
				return ends()
			}
			if s[at] != ']' {
				return fail(at)
			}
			at++
		default:
			return fail(at)
		}
	}
	return legs, nil
}

// find calls emit for all parts of n that legs lead to, in the order of the text, until
// it returns false.
func (n *jsonNode) find(legs []jsonLeg, emit func(*jsonNode) bool) bool {
	if len(legs) == 0 {
		return emit(n)
	}
	l, rest := legs[0], legs[1:]
	switch l.kind {
	case '.':
		if n.kind == '{' {
			for i, v := range n.items {
				if (l.all || n.keys[i] == l.key) && !v.find(rest, emit) {
					return false
				}
			}
		}
	case '[':
		if n.kind != '[' {
			if l.from == 0 && !l.all && !l.isRange {
				return n.find(rest, emit)
			}
			return true
		}
		from, to := 0, len(n.items)-1
		if !l.all {
			from, to = jsonIndex(l.from, len(n.items)), jsonIndex(l.to, len(n.items))
			if from < 0 && !l.isRange {
				return true
			}
		}
		for i := max(from, 0); i <= min(to, len(n.items)-1); i++ {
			if !n.items[i].find(rest, emit) {
				return false
			}
		}
	case '*':
		seen := map[*jsonNode]bool{}
		var found []*jsonNode
		var walk func(v *jsonNode)
		walk = func(v *jsonNode) {
			v.find(rest, func(x *jsonNode) bool {
				if !seen[x] {
					seen[x] = true
					found = append(found, x)
				}
				return true
			})
			for _, x := range v.items {
				walk(x)
			}
		}
		walk(n)
		slices.SortStableFunc(found, func(a, b *jsonNode) int { return cmp.Compare(a.at, b.at) })
		for _, x := range found {
			if !emit(x) {
				return false
			}
		}
	}
	return true
}

func (n *jsonNode) first(legs []jsonLeg) (found *jsonNode) {
	n.find(legs, func(x *jsonNode) bool { found = x; return false })
	return found
}

// change is what a function does at a path.
type jsonChangeKind struct{ existing, missing bool }

// set replaces or adds the value at a path. n is changed.
func (n *jsonNode) set(legs []jsonLeg, v *jsonNode, kind jsonChangeKind) {
	if len(legs) == 0 {
		if kind.existing {
			at := n.at
			*n = *v
			n.at = at
		}
		return
	}
	last := legs[len(legs)-1]
	parent := n.first(legs[:len(legs)-1])
	if parent == nil {
		return
	}
	if last.kind == '.' {
		if parent.kind != '{' {
			return
		}
		if i := slices.Index(parent.keys, last.key); i >= 0 {
			if kind.existing {
				parent.items[i] = v
			}
		} else if kind.missing {
			parent.keys, parent.items = append(parent.keys, last.key), append(parent.items, v)
		}
		return
	}
	if parent.kind != '[' {
		if last.from == 0 && kind.existing || last.from < 0 && kind.existing && kind.missing {
			at := parent.at
			*parent = *v
			parent.at = at
		} else if last.from != 0 && kind.missing {
			old := *parent
			*parent = jsonNode{kind: '[', at: old.at, items: []*jsonNode{&old, v}}
		}
		return
	}
	if i := jsonIndex(last.from, len(parent.items)); i >= 0 && i < len(parent.items) {
		if kind.existing {
			parent.items[i] = v
		}
	} else if kind.missing {
		parent.items = append(parent.items, v)
	}
}

// remove takes away what a path leads to, which is not n itself.
func (n *jsonNode) remove(legs []jsonLeg) {
	last := legs[len(legs)-1]
	parent := n.first(legs[:len(legs)-1])
	switch {
	case parent == nil:
	case last.kind == '.' && parent.kind == '{':
		if i := slices.Index(parent.keys, last.key); i >= 0 {
			parent.keys, parent.items = slices.Delete(parent.keys, i, i+1), slices.Delete(parent.items, i, i+1)
		}
	case last.kind == '[' && parent.kind == '[':
		if i := jsonIndex(last.from, len(parent.items)); i >= 0 && i < len(parent.items) {
			parent.items = slices.Delete(parent.items, i, i+1)
		}
	}
}

// mergeNodes is JSON_MERGE_PRESERVE.
func mergeNodes(a, b *jsonNode) *jsonNode {
	if a.kind == '{' && b.kind == '{' {
		out := &jsonNode{kind: '{', keys: slices.Clone(a.keys), items: slices.Clone(a.items)}
		for i, k := range b.keys {
			if at := keyIndex(a.keys, k); at >= 0 {
				if keyIndex(b.keys, k) == i { // of several, the first
					out.items[at] = mergeNodes(out.items[at], b.items[i])
				}
			} else {
				out.keys, out.items = append(out.keys, k), append(out.items, b.items[i])
			}
		}
		return out
	}
	list := func(n *jsonNode) []*jsonNode {
		if n.kind == '[' {
			return n.items
		}
		return []*jsonNode{n}
	}
	return &jsonNode{kind: '[', items: append(slices.Clone(list(a)), list(b)...)}
}

// patchNode is JSON_MERGE_PATCH.
func patchNode(a, b *jsonNode) *jsonNode {
	if b.kind != '{' {
		return b
	}
	if a == nil || a.kind != '{' {
		a = &jsonNode{kind: '{'}
	}
	out := &jsonNode{kind: '{'}
	add := func(k string, v *jsonNode) { out.keys, out.items = append(out.keys, k), append(out.items, v) }
	for i, k := range a.keys {
		if at := keyIndex(b.keys, k); at < 0 {
			add(k, a.items[i])
		} else if b.items[at].kind != 'n' {
			add(k, patchNode(a.items[i], b.items[at]))
		}
	}
	for i, k := range b.keys {
		if b.items[i].kind != 'n' && keyIndex(a.keys, k) < 0 {
			add(k, patchNode(nil, b.items[i]))
		}
	}
	return out
}

// holds is JSON_CONTAINS.
func (n *jsonNode) holds(v *jsonNode) bool {
	switch n.kind {
	case '[':
		if v.kind == '[' {
			return !slices.ContainsFunc(v.items, func(x *jsonNode) bool { return !n.holds(x) })
		}
		return slices.ContainsFunc(n.items, func(x *jsonNode) bool { return x.holds(v) })
	case '{':
		if v.kind != '{' {
			return false
		}
		for i, k := range v.keys {
			at := keyIndex(n.keys, k)
			if at < 0 || !n.items[at].holds(v.items[i]) {
				return false
			}
		}
		return true
	}
	return v.scalar() && equalScalars(n, v)
}

// overlaps is JSON_OVERLAPS.
func (n *jsonNode) overlaps(v *jsonNode) bool {
	same := func(a, b *jsonNode) bool {
		if a.scalar() && b.scalar() {
			return equalScalars(a, b)
		}
		return a.kind == b.kind && string(a.normal(nil)) == string(b.normal(nil))
	}
	switch {
	case n.kind == '[' && v.kind == '[':
		return slices.ContainsFunc(n.items, func(x *jsonNode) bool {
			return slices.ContainsFunc(v.items, func(y *jsonNode) bool { return same(x, y) })
		})
	case n.kind == '[':
		return slices.ContainsFunc(n.items, func(x *jsonNode) bool { return same(x, v) })
	case v.kind == '[':
		return v.overlaps(n)
	case n.kind == '{' && v.kind == '{':
		for i, k := range n.keys {
			if at := keyIndex(v.keys, k); at >= 0 && same(n.items[i], v.items[at]) {
				return true
			}
		}
		return false
	}
	return same(n, v)
}

func (n *jsonNode) depth() int {
	most := 0
	for _, v := range n.items {
		most = max(most, v.depth())
	}
	return most + 1
}

func (n *jsonNode) typeName() string {
	switch n.kind {
	case '{':
		return "OBJECT"
	case '[':
		return "ARRAY"
	case '"':
		return "STRING"
	case 't', 'f':
		return "BOOLEAN"
	case 'n':
		return "NULL"
	}
	if strings.IndexByte(n.raw, '.') >= 0 {
		return "DOUBLE"
	}
	return "INTEGER"
}
