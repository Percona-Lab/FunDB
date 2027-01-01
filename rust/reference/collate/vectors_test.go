//go:build reference

package store

import (
	"strings"
	"testing"
)

// TestWriteCollations writes what the Go version says about texts and patterns.
func TestWriteCollations(t *testing.T) {
	n := times(t, 4000)
	r := newRand()
	var v vectors
	for range n {
		a := text(r, 1+r.IntN(40))
		b := variant(r, a)
		cut := 1 + r.IntN(6)
		for c := range collationCount {
			pa, _ := StringValue(a).Collated(c).keyPrefix(cut).([]byte)
			pb, _ := StringValue(b).Collated(c).keyPrefix(cut).([]byte)
			v.add(int(c), a, b, CompareText(a, b, c), cut, strings.Compare(string(pa), string(pb)))
		}
	}
	v.write(t, "compare")

	// The first of all weights, for every character.
	v = vectors{}
	step := 97
	if n > 4000 {
		step = 1
	}
	for c := rune(0); c < 0x110000; c += rune(step) {
		if c >= 0xd800 && c < 0xe000 {
			continue
		}
		v.add(string(c), AppendWeight(nil, string(c), CaseSensitive), AppendWeight(nil, string(c), IgnoreCaseOnly), AppendWeight(nil, string(c), IgnoreCase))
	}
	v.write(t, "characters")

	v = vectors{}
	escapes := []rune{'\\', '\\', '\\', 0, '|', '%', '_', 'a', 'é'}
	for range n {
		s := text(r, 1+r.IntN(30))
		p := []rune(s)
		if r.IntN(3) == 0 {
			p = []rune(variant(r, s))
		}
		var b strings.Builder
		for i := 0; i < len(p); i++ {
			switch r.IntN(8) {
			case 0:
				b.WriteByte('_')
			case 1:
				b.WriteByte('%')
				i += r.IntN(len(p))
			case 2:
				if r.IntN(3) == 0 {
					b.WriteRune(escapes[r.IntN(len(escapes))])
				}
				b.WriteRune(p[i])
			default:
				b.WriteRune(p[i])
			}
		}
		if r.IntN(5) == 0 {
			b.WriteByte('%')
		}
		if r.IntN(50) == 0 {
			b.WriteByte(0xff)
		}
		pattern := b.String()
		if r.IntN(10) == 0 {
			pattern = "%" + pattern
		}
		if groups := strings.Count(pattern, "%"); groups > 28 {
			continue // the Go version can take for ever
		}
		e := escapes[r.IntN(len(escapes))]
		for c := range collationCount {
			v.add(int(c), pattern, int(e), s, LikePattern(pattern, e, c)(s))
		}
	}
	v.write(t, "like")

	v = vectors{}
	for range n / 4 {
		s := text(r, 20)
		v.add(s, strings.ToLower(s), strings.ToUpper(s))
	}
	var all strings.Builder
	for c := rune(0); c < 0x110000; c++ {
		if strings.ToLower(string(c)) != string(c) || strings.ToUpper(string(c)) != string(c) {
			all.WriteRune(c)
		}
	}
	v.add(all.String(), strings.ToLower(all.String()), strings.ToUpper(all.String()))
	v.write(t, "case")
}
