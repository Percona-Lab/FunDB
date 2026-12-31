package store

import (
	"encoding/hex"
	"encoding/json"
	"net/netip"
	"strconv"
	"strings"
)

// Values of MariaDB's types UUID, INET6 and INET4 have in S the bytes by which
// they are ordered. For addresses these are the bytes of the address.

// addresses are the types, with the number of bytes and of characters.
var addresses = map[ColumnType]struct {
	kind         Kind
	bytes, chars int
}{UUIDType: {UUID, 16, 36}, Inet6Type: {Inet6, 16, 39}, Inet4Type: {Inet4, 4, 15}}

// IsAddress reports whether the type is UUID, INET6 or INET4.
func (t ColumnType) IsAddress() bool { return t == UUIDType || t == Inet6Type || t == Inet4Type }

// IsAddress reports whether v is of one of the types UUID, INET6 and INET4.
func (v Value) IsAddress() bool { return v.K >= UUID && v.K <= Inet4 }

// AddressType returns the column type for values of kind k.
func (k Kind) AddressType() ColumnType {
	return [...]ColumnType{UUIDType, Inet6Type, Inet4Type}[k-UUID]
}

// AddressKind returns the kind of the values, and how long they are in bytes and
// as text.
func (t ColumnType) AddressKind() (kind Kind, bytes, chars int) {
	a := addresses[t]
	return a.kind, a.bytes, a.chars
}

// swapped returns a UUID in the order in which it is compared: if its version is
// one of those that have the time in them, its parts are taken from the last to
// the first.
func swapped(s string) string { return s[10:16] + s[8:10] + s[6:8] + s[4:6] + s[0:4] }

func unswapped(s string) string { return s[12:16] + s[10:12] + s[8:10] + s[6:8] + s[0:6] }

// AddressFromBytes returns the value with the bytes s, which are those of the
// text in their order.
func AddressFromBytes(kind Kind, s string) (Value, bool) {
	switch kind {
	case Inet4:
		return sized(kind, s, 4)
	case Inet6:
		return sized(kind, s, 16)
	}
	if len(s) != 16 {
		return Value{}, false
	}
	if version, variant := s[6], s[8]; variant&0x80 != 0 && version > 0 && version < 0x60 {
		s = swapped(s)
	} else if version >= 0x80 && variant > 0 && variant <= 0x80 { // it would be taken for one that is swapped
		return Value{}, false
	}
	return Value{K: UUID, S: s}, true
}

// StoredAddress returns the value with the bytes that keys have.
func StoredAddress(kind Kind, s string) (Value, bool) {
	if kind == Inet4 {
		return sized(kind, s, 4)
	}
	return sized(kind, s, 16)
}

func sized(kind Kind, s string, size int) (Value, bool) {
	if len(s) != size {
		return Value{}, false
	}
	return Value{K: kind, S: s}, true
}

// AddressBytes returns the bytes of an address or UUID in the order of its text.
func (v Value) AddressBytes() string {
	if v.K == UUID && v.S[6]&0x80 != 0 && v.S[8] > 0 && v.S[8] < 0x60 {
		return unswapped(v.S)
	}
	return v.S
}

// ParseAddress reads the text of an address or UUID.
func ParseAddress(kind Kind, s string) (Value, bool) {
	switch kind {
	case Inet4:
		b, ok := parseInet4(s)
		if !ok {
			return Value{}, false
		}
		return Value{K: kind, S: b}, true
	case Inet6:
		if b, ok := parseInet4(s); ok { // as MariaDB maps it
			return Value{K: kind, S: strings.Repeat("\x00", 10) + "\xff\xff" + b}, true
		}
		a, err := netip.ParseAddr(s)
		if err != nil || !a.Is6() || a.Zone() != "" {
			return Value{}, false
		}
		b := a.As16()
		return Value{K: kind, S: string(b[:])}, true
	}
	var digits [32]byte
	n := 0
	for i := range len(s) {
		if s[i] == '-' && n > 0 {
			continue
		}
		if n == len(digits) {
			return Value{}, false
		}
		digits[n] = s[i]
		n++
	}
	var b [16]byte
	if n < len(digits) || s[len(s)-1] == '-' {
		return Value{}, false
	}
	if _, err := hex.Decode(b[:], digits[:]); err != nil {
		return Value{}, false
	}
	return AddressFromBytes(kind, string(b[:]))
}

// parseInet4 reads four numbers of up to three digits each.
func parseInet4(s string) (string, bool) {
	var b [4]byte
	for i := range b {
		part, rest, more := strings.Cut(s, ".")
		if more != (i < 3) || part == "" || len(part) > 3 {
			return "", false
		}
		n := 0
		for _, c := range []byte(part) {
			if c < '0' || c > '9' {
				return "", false
			}
			n = n*10 + int(c-'0')
		}
		if n > 255 {
			return "", false
		}
		b[i], s = byte(n), rest
	}
	return string(b[:]), true
}

func (v Value) addressText() string {
	switch v.K {
	case Inet4:
		return inet4Text(v.S)
	case Inet6:
		return inet6Text(v.S)
	}
	s := v.AddressBytes()
	var b [36]byte
	at := 0
	for i := range 16 {
		if i == 4 || i == 6 || i == 8 || i == 10 {
			b[at] = '-'
			at++
		}
		const digits = "0123456789abcdef"
		b[at], b[at+1] = digits[s[i]>>4], digits[s[i]&15]
		at += 2
	}
	return string(b[:])
}

func inet4Text(s string) string {
	b := make([]byte, 0, 15)
	for i := range 4 {
		if i > 0 {
			b = append(b, '.')
		}
		b = strconv.AppendUint(b, uint64(s[i]), 10)
	}
	return string(b)
}

// inet6Text leaves out the longest sequence of zeros, even if it is only one group.
func inet6Text(s string) string {
	group := func(i int) uint64 { return uint64(s[2*i])<<8 | uint64(s[2*i+1]) }
	from, zeros := 0, 0
	for i := 0; i < 8; i++ {
		n := 0
		for i+n < 8 && group(i+n) == 0 {
			n++
		}
		if n > zeros {
			from, zeros = i, n
		}
		i += n
	}
	b := make([]byte, 0, 39)
	for i := 0; i < 8; i++ {
		if i == from && zeros > 0 {
			b = append(b, "::"...)
			i += zeros - 1
			continue
		}
		if i == 6 && from == 0 && (zeros == 6 || zeros == 5 && group(5) == 0xffff) {
			if zeros == 5 {
				b = append(b, ':')
			}
			return string(append(b, inet4Text(s[12:])...))
		}
		if i > 0 && b[len(b)-1] != ':' {
			b = append(b, ':')
		}
		b = strconv.AppendUint(b, group(i), 16)
	}
	return string(b)
}

// plainValue has the fields of a Value but not its methods.
type plainValue Value

// MarshalJSON writes the bytes of addresses as text, as they need not be valid
// UTF-8.
func (v Value) MarshalJSON() ([]byte, error) {
	if v.IsAddress() {
		v.S = v.addressText()
	}
	return json.Marshal(plainValue(v))
}

func (v *Value) UnmarshalJSON(b []byte) error {
	if err := json.Unmarshal(b, (*plainValue)(v)); err != nil {
		return err
	}
	if v.IsAddress() {
		*v, _ = ParseAddress(v.K, v.S)
	}
	return nil
}

// InMySQL returns c as a server without these types can have it: as text.
func (c *Column) InMySQL() *Column {
	size, isAddress := map[ColumnType]int{UUIDType: 36, Inet6Type: 39, Inet4Type: 15}[c.Type]
	own := *c
	if c.RowTime != "" { // later than a TIMESTAMP of MySQL can be
		own.Type, own.RowTime = DatetimeType, ""
		return &own
	}
	if !isAddress {
		return c
	}
	own.Type, own.Length = Varchar, size
	if c.Type == UUIDType {
		own.Type = Char
	}
	if c.Default != nil && !c.Default.IsNull() {
		v := StringValue(c.Default.String())
		own.Default = &v
	}
	return &own
}
