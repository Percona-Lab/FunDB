//go:build reference

package store

import (
	"encoding/binary"
	"math/rand/v2"
	"os"
	"strconv"
	"strings"
	"testing"
)

// The vectors are files of records: the number of fields, then each field with its length
// before it, all as 32-bit little-endian numbers.
type vectors struct{ b []byte }

func (v *vectors) add(fields ...any) {
	v.b = binary.LittleEndian.AppendUint32(v.b, uint32(len(fields)))
	for _, f := range fields {
		var x []byte
		switch f := f.(type) {
		case string:
			x = []byte(f)
		case []byte:
			x = f
		case bool:
			x = []byte{0}
			if f {
				x[0] = 1
			}
		case int:
			x = binary.LittleEndian.AppendUint64(nil, uint64(f))
		case int64:
			x = binary.LittleEndian.AppendUint64(nil, uint64(f))
		case uint64:
			x = binary.LittleEndian.AppendUint64(nil, f)
		case Value:
			x = valueField(nil, f)
		case Row:
			for _, c := range f {
				x = valueField(x, c)
			}
		default:
			panic(f)
		}
		v.b = append(binary.LittleEndian.AppendUint32(v.b, uint32(len(x))), x...)
	}
}

// valueField writes kind, scale, number, length of the text, text.
func valueField(b []byte, v Value) []byte {
	b = binary.LittleEndian.AppendUint64(append(b, byte(v.K), v.Scale), v.N)
	return append(binary.LittleEndian.AppendUint32(b, uint32(len(v.S))), v.S...)
}

func (v *vectors) write(t *testing.T, name string) {
	if err := os.WriteFile(os.Getenv("OUT")+"/"+name+".vec", v.b, 0o644); err != nil {
		t.Fatal(err)
	}
}

// times is how many of everything there are to be.
func times(t *testing.T, n int) int {
	if os.Getenv("OUT") == "" {
		t.Skip("no OUT")
	}
	f, err := strconv.ParseFloat(os.Getenv("N"), 64)
	if err != nil {
		f = 1
	}
	return int(float64(n) * f)
}

func newRand() *rand.Rand {
	seed, _ := strconv.ParseUint(os.Getenv("SEED"), 10, 64)
	return rand.New(rand.NewPCG(seed, 1))
}

var alphabets = []string{
	"abcABC", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 -_.,%\\/@#\t\n'\"()", "aAbB  ", "%_ab\\", "aáàâäãåæéèêëçñöøßÿÀÉsS",
	"\x00\x01\x1f\x7fab\u00ad\u200d", "жшщёЖШ абв", "日本語カタカナひらがなｶﾅ", "각힣가나다한글각", "🙂🙃👨\u200d👩\u200d👧e\u0301o\u0308", "ﬁﬂ㎏ﷺ½²③Ⅳǅ", "\U00017000\U00020000\U0002b820\u4db6\ufa0e\ue000\U0010ffff",
}

func text(r *rand.Rand, most int) string {
	var b strings.Builder
	from := []rune(alphabets[r.IntN(len(alphabets))])
	for range r.IntN(most + 1) {
		switch r.IntN(400) {
		case 0:
			b.WriteByte(byte(r.Uint32())) // mostly damaged
		case 1:
			b.WriteRune(rune(r.IntN(0x110000)))
		case 2:
			b.WriteRune(rune(r.IntN(0x3000)))
		case 3:
			from = []rune(alphabets[r.IntN(len(alphabets))])
		default:
			b.WriteRune(from[r.IntN(len(from))])
		}
	}
	return b.String()
}

// variant changes a text a little, so that it is often equal or nearly equal to the first.
func variant(r *rand.Rand, s string) string {
	switch r.IntN(9) {
	case 0:
		return strings.ToUpper(s)
	case 1:
		return strings.ToLower(s)
	case 2:
		return s + strings.Repeat(" ", r.IntN(3))
	case 3:
		return s + text(r, 3)
	case 4:
		if s != "" {
			return s[:r.IntN(len(s))]
		}
	case 5:
		at := r.IntN(len(s) + 1)
		return s[:at] + "\u0301" + s[at:]
	case 6:
		at := r.IntN(len(s) + 1)
		return s[:at] + "\x01" + s[at:]
	case 7:
		c := []rune(s)
		if len(c) > 0 {
			i := r.IntN(len(c))
			c[i] = []rune(text(r, 1) + "x")[0]
		}
		return string(c)
	}
	return text(r, 20)
}
