package store

import (
	"encoding/json"
	"math/rand/v2"
	"net/netip"
	"slices"
	"strings"
	"testing"
)

func TestAddresses(t *testing.T) {
	for in, want := range map[string]string{ // as MariaDB shows them
		"1:2:3:4:5:6:7:0": "1:2:3:4:5:6:7::", "1:0:3:4:5:6:7:8": "1::3:4:5:6:7:8", "1:0:3:0:0:6:0:0": "1:0:3::6:0:0", "0:2:3:4:5:6:7:0": "::2:3:4:5:6:7:0",
		"::0.1.0.0": "::0.1.0.0", "::0.0.1.0": "::100", "::FFFF:1.2.3.4": "::ffff:1.2.3.4", "1.2.3.4": "::ffff:1.2.3.4", "::": "::", "fe80::1": "fe80::1", "::1": "::1",
	} {
		v, ok := ParseAddress(Inet6, in)
		if !ok || v.String() != want {
			t.Errorf("%s: %s, not %s", in, v, want)
		}
	}
	for kind, wrong := range map[Kind][]string{
		Inet6: {"", "x", "1:2", "::1%eth0", "1.2.3", "::12345"},
		Inet4: {"", "1.2.3", "1.2.3.4.5", "256.1.1.1", "::1", "1.2.3.1000", "1..2.3"},
		UUID:  {"", "0", "{00000000-0000-0000-0000-000000000001}", "00000000-0000-0000-0000-00000000000g", "00000000-0000-0000-0000-0000000000011", "00000000-0000-8000-0100-000000000000"},
	} {
		for _, s := range wrong {
			if v, ok := ParseAddress(kind, s); ok || !v.IsNull() {
				t.Errorf("%q is taken for %s", s, v)
			}
		}
	}
	for range 10000 {
		var b [16]byte
		for i := range b {
			if b[i] = byte(rand.Uint32()); rand.IntN(3) == 0 {
				b[i] = 0
			}
		}
		for _, kind := range []Kind{UUID, Inet6, Inet4} {
			s := string(b[:])
			if kind == Inet4 {
				s = s[:4]
			}
			v, ok := AddressFromBytes(kind, s)
			if !ok { // see there
				if kind != UUID || b[6] < 0x80 {
					t.Fatalf("%x is refused", s)
				}
				continue
			}
			if v.AddressBytes() != s {
				t.Fatalf("%x becomes %x", s, v.AddressBytes())
			}
			again, ok := ParseAddress(kind, v.String())
			if !ok || again != v {
				t.Fatalf("%x is not that of its text %s", s, v)
			}
			if kind == Inet6 && netip.MustParseAddr(v.String()) != netip.AddrFrom16(b) {
				t.Fatalf("%x is not %s", s, v)
			}
			text, err := json.Marshal(v)
			var back Value
			if err != nil || json.Unmarshal(text, &back) != nil || back != v {
				t.Fatalf("%s becomes %s as JSON", v, back)
			}
			if stored, ok := StoredAddress(kind, v.S); !ok || stored != v {
				t.Fatal("not the stored value")
			}
		}
	}
	// Those with a time in their version are ordered by their parts from the last one on.
	var got []string
	var list []Value
	for _, s := range []string{"ffffffff-0000-1000-8000-000000000001", "00000000-ffff-4000-8000-000000000002", "00000000-0000-7000-8000-000000000000", "00000001-0000-0000-0000-000000000000"} {
		v, _ := ParseAddress(UUID, s)
		list = append(list, v)
	}
	slices.SortFunc(list, func(a, b Value) int { return strings.Compare(a.S, b.S) })
	for _, v := range list {
		got = append(got, v.String()[:8])
	}
	if want := "00000000 ffffffff 00000000 00000001"; strings.Join(got, " ") != want {
		t.Errorf("order %s", got)
	}
}

func TestAddressRows(t *testing.T) {
	columns := []*Column{{ID: 1, Name: "a", Type: UUIDType, NotNull: true}, {ID: 2, Name: "b", Type: Inet4Type}, {ID: 3, Name: "c", Type: Inet6Type}, {ID: 4, Name: "d", Type: UUIDType}}
	table := (&Table{ID: 1, Columns: columns, PrimaryKey: []int{0, 1}}).Bound("s", "t")
	for _, text := range []string{"00000000-0000-0000-0000-000000000000", "00ff00ff-00ff-10ff-80ff-00ffff000000", "ffffffff-ffff-ffff-ffff-ffffffffffff"} {
		a, _ := ParseAddress(UUID, text)
		for _, b := range []string{"0.0.0.0", "0.255.0.255", "255.255.255.255", "1.2.3.0"} {
			i, _ := ParseAddress(Inet4, b)
			six, _ := ParseAddress(Inet6, b)
			for _, row := range []Row{{a, i, six, a}, {a, i, {}, {}}} {
				got, err := table.DecodeRow(table.RowKey(row), table.EncodeRow(row, nil))
				if err != nil || !slices.Equal(got, row) {
					t.Fatal(got, row, err)
				}
			}
		}
	}
}
