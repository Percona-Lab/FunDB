package store

import (
	"slices"
	"sort"
	"strings"
	"unicode/utf8"
)

// PARTITION BY KEY has to choose the same partitions as MySQL and MariaDB do: EXCHANGE
// PARTITION and queries of single partitions rely on it. How they do it was found out by
// trying many values on both. The hash goes over what InnoDB stores for a column, or for
// text over its weights. test/testdata/partition_key.sql compares all types.

// keyHash returns the hash of the values that a row has in cols.
func keyHash(t *Table, cols []int, row Row, by *Division) uint32 {
	h := hasher{1, 4}
	for _, i := range slices.Sorted(slices.Values(cols)) { // whatever their order in KEY
		h.column(t.Columns[i], row[i], by)
	}
	return uint32(h.sum)
}

type hasher struct{ sum, step uint64 }

func (h *hasher) add(b byte) {
	h.sum ^= (h.sum&63+h.step)*uint64(b) + h.sum<<8
	h.step += 3
}

func (h *hasher) bytes(b []byte) {
	for _, x := range b {
		h.add(x)
	}
}

// letters is for numbers, which count as text in latin1 that ignores case and spaces at the
// end.
func (h *hasher) letters(b []byte) {
	for len(b) > 0 && b[len(b)-1] == ' ' {
		b = b[:len(b)-1]
	}
	for _, x := range b {
		switch {
		case x >= 'a' && x <= 'z':
			x -= 0x20
		case x >= 0xc0:
			x = latin1Weights[x-0xc0]
		}
		h.add(x)
	}
}

// latin1Weights are those of the characters from 0xc0 on in latin1_swedish_ci.
const latin1Weights = "AAAA\\[\\CEEEEIIIIDNOOOO]\xd7\xd8UUUYY\xde\xdf" +
	"AAAA\\[\\CEEEEIIIIDNOOOO]\xf7\xd8UUUYY\xde\xff"

func (h *hasher) column(c *Column, v Value, by *Division) {
	if v.IsNull() {
		h.sum ^= h.sum<<1 | 1
		return
	}
	if c.Type.IsText() {
		h.text(c, v.S)
		return
	}
	var buf [40]byte
	if c.Type == BitType {
		h.bytes(appendBig(buf[:0], v.N, 8))
		return
	}
	b := c.appendLogged(buf[:0], c.loggedType(), v)
	switch {
	case c.Type == DatetimeType || c.Type == TimestampType || c.Type == TimeType || c.Type.IsList(),
		c.Type == DateType && by.MariaDB, by.Algorithm == 1:
		h.bytes(b)
	default:
		h.letters(b)
	}
}

func (h *hasher) weight(w uint16) {
	h.add(byte(w >> 8))
	h.add(byte(w))
}

// isHangul tells the syllables, whose weights in MariaDB are not those of their parts.
func isHangul(r rune) bool { return r >= 0xac00 && r <= 0xd7a3 }

func (h *hasher) text(c *Column, s string) {
	switch {
	case c.Binary:
		h.bytes([]byte(s))
		if c.Type == Char {
			for range c.Length - len(s) {
				h.add(0)
			}
		}
		return
	case c.Collation == BinaryPad || c.Collation == Binary:
		h.bytes([]byte(strings.TrimRight(s, " ")))
		return
	case c.Collation == IgnoreCasePad:
		for s != "" {
			at := strings.IndexFunc(s, isHangul)
			if at < 0 {
				at = len(s)
			}
			w := AppendWeight(nil, s[:at], c.Collation)
			for i := 0; i+1 < len(w); i += 2 {
				h.weight(newerWeight(uint16(w[i])<<8 | uint16(w[i+1])))
			}
			if s = s[at:]; s != "" {
				r, n := utf8.DecodeRuneInString(s)
				h.weight(0xfbc1)
				h.weight(uint16(r))
				s = s[n:]
			}
		}
		return
	case c.Type == Char: // it is stored with spaces at the end
		if n := 4*c.Length - len(s); n > 0 {
			s += strings.Repeat(" ", n)
		}
	}
	// FNV-1a, but for 16 bits at a time
	h.sum ^= 14695981039346656037
	w := AppendWeight(nil, s, c.Collation)
	for i := 0; i+1 < len(w); i += 2 {
		h.sum = (h.sum ^ (uint64(w[i])<<8 | uint64(w[i+1]))) * 1099511628211
	}
}

// newerWeight returns the weight that a character has in Unicode 14, as in the collations
// of MariaDB that are called uca1400, for that in Unicode 9.
func newerWeight(w uint16) uint16 {
	i := sort.Search(len(newerWeights), func(i int) bool { return newerWeights[i][0] > int(w) })
	if i == 0 {
		return w
	}
	return uint16(int(w) + newerWeights[i-1][1])
}

// newerWeights tells how much larger the weights are from some weight on. Characters that
// are not in Unicode 9 have none here.
var newerWeights = [][2]int{
	{0x206, 0}, {0x21e, 1}, {0x222, 2}, {0x226, 5}, {0x231, 6}, {0x234, 7}, {0x239, 8}, {0x262, 9}, {0x269, 10}, {0x289, 11},
	{0x2be, 12}, {0x2c4, 13}, {0x2cd, 15}, {0x2e0, 24}, {0x2e8, 27}, {0x305, 29}, {0x36f, 37}, {0x38d, 38}, {0x396, 39}, {0x398, 40},
	{0x3a4, 41}, {0x3ca, 45}, {0x3ec, 47}, {0x3ed, 49}, {0x409, 65}, {0x41e, 432}, {0x41f, 64}, {0x455, 63}, {0x45c, 64}, {0x477, 69},
	{0x47d, 71}, {0x4a8, 73}, {0x4f6, 86}, {0x501, 103}, {0x502, 106}, {0x512, 107}, {0x51c, 132}, {0x54a, 133}, {0x585, 134}, {0x586, 135},
	{0x7e6, 136}, {0x918, 338}, {0xa42, 340}, {0xd5c, 341}, {0xd7e, 344}, {0xd8a, 345}, {0xd92, 371}, {0xd96, 387}, {0xfa1, 388}, {0xfd6, 505},
	{0x1183, 507}, {0x11c7, 509}, {0x12a9, 619}, {0x15a9, 635}, {0x15b8, 636}, {0x15c0, 644}, {0x15c1, 646}, {0x15cd, 647}, {0x15d9, 651}, {0x15e8, 684},
	{0x15fa, 730}, {0x15fb, 881}, {0x16ce, 889}, {0x16e2, 895}, {0x17ab, 912}, {0x183f, 914}, {0x1aab, 935}, {0x1b71, 946}, {0x1b82, 947}, {0x1ba7, 1056},
	{0x1c07, 1058}, {0x1c0a, 1060}, {0x1c17, 1062}, {0x1c1d, 1066}, {0x1c1f, 1067}, {0x1c38, 1068}, {0x1c3d, 1070}, {0x1c4e, 1071}, {0x1c85, 1072}, {0x1c95, 1073},
	{0x1cf8, 1074}, {0x1cfc, 1075}, {0x1d0f, 1076}, {0x1d2b, 1077}, {0x1d46, 1078}, {0x1d47, 1079}, {0x1d73, 1080}, {0x1d77, 1081}, {0x1d91, 1083}, {0x1d98, 1084},
	{0x1da1, 1085}, {0x1daa, 1086}, {0x1ddd, 1088}, {0x1df0, 1089}, {0x1e25, 1090}, {0x1e3d, 1080}, {0x1e3e, 1089}, {0x1e4d, 1090}, {0x1e61, 1091}, {0x1e6e, 1093},
	{0x1e76, 1094}, {0x1e7c, 1095}, {0x1e80, 1096}, {0x1e88, 1097}, {0x1e90, 1088}, {0x1e91, 1096}, {0x1e95, 1098}, {0x1eac, 1099}, {0x1eb5, 1100}, {0x1ec5, 1101},
	{0x1ec8, 1102}, {0x1f47, 1103}, {0x1f54, 1104}, {0x1f5a, 1105}, {0x1f99, 1106}, {0x1fa9, 1107}, {0x1fad, 1108}, {0x2214, 1109}, {0x2291, 1110}, {0x22a5, 1111},
	{0x2319, 1112}, {0x2325, 1114}, {0x2328, 1115}, {0x232c, 1118}, {0x236e, 1120}, {0x2371, 1121}, {0x2386, 1122}, {0x2387, 1123}, {0x2392, 1124}, {0x2399, 1125},
	{0x239c, 1126}, {0x23a3, 1127}, {0x23b1, 1128}, {0x23d7, 1129}, {0x23f2, 1140}, {0x24b8, 1141}, {0x24b9, 1142}, {0x24ee, 1143}, {0x24f0, 1144}, {0x24f1, 1145},
	{0x2507, 1146}, {0x2508, 1147}, {0x2556, 1148}, {0x2558, 1149}, {0x2559, 1150}, {0x2561, 1151}, {0x2562, 1152}, {0x2564, 1153}, {0x2565, 1154}, {0x25be, 1155},
	{0x25c0, 1156}, {0x25c1, 1157}, {0x2610, 1158}, {0x2611, 1159}, {0x261c, 1160}, {0x261d, 1161}, {0x264d, 1162}, {0x264e, 1163}, {0x264f, 1164}, {0x2650, 1165},
	{0x2651, 1166}, {0x2652, 1167}, {0x2653, 1168}, {0x2672, 1169}, {0x26ba, 1170}, {0x2700, 1171}, {0x28bf, 1172}, {0x2963, 1173}, {0x29f5, 1174}, {0x2a5e, 1175},
	{0x2b70, 1177}, {0x2b71, 1178}, {0x2c4b, 1179}, {0x2c71, 1353}, {0x2c89, 1360}, {0x2c98, 1470}, {0x2cd2, 1471}, {0x2cd4, 1472}, {0x2cfb, 1473}, {0x2d07, 1474},
	{0x2d09, 1475}, {0x2d0d, 1476}, {0x2d15, 1477}, {0x2d1d, 1478}, {0x2d1e, 1479}, {0x2d2f, 1480}, {0x2d34, 1445}, {0x2d35, 1455}, {0x2d36, 1478}, {0x2db7, 1479},
	{0x2db9, 1480}, {0x2dbb, 1482}, {0x2dbd, 1487}, {0x2dc1, 1488}, {0x2dc8, 1489}, {0x2dcd, 1491}, {0x2dce, 1492}, {0x2ddb, 1493}, {0x2e86, 1602}, {0x2f73, 1604},
	{0x2f7a, 1605}, {0x2fd1, 1628}, {0x30c5, 1629}, {0x30ca, 1623}, {0x30cb, 1628}, {0x30e4, 1664}, {0x3105, 1665}, {0x3108, 1666}, {0x3114, 1668}, {0x32d6, 1659},
	{0x32d7, 1667}, {0x331c, 1668}, {0x36bc, 1684}, {0x3bd3, 1716}, {0x3bf5, 49100}, {0x3bf6, 49099}, {0x3bf7, 49098}, {0x3bf8, 49097}, {0x3bf9, 49096}, {0x3bfa, 49095},
	{0x3bfb, 49094}, {0x3bfc, 49093}, {0x3bfd, 49092}, {0x3bfe, 49091}, {0x3bff, 49090}, {0x3c00, 49089}, {0x3c01, 49088}, {0x3c02, 49087}, {0x3c03, 49086}, {0x3c04, 49085},
	{0x3c05, 49084}, {0x3c06, 49083}, {0x3c07, 49082}, {0x3c08, 1717}, {0x3d7f, 1718}, {0x3d80, 1744}, {0x3d81, 1718}, {0x3d89, 1719}, {0x3d8c, 2005}, {0x3d8f, 2006},
	{0x3d94, 2007}, {0x3d9e, 2009}, {0x3db9, 1963}, {0x3dba, 2008}, {0x3dbf, 2010}, {0x4270, 2011}, {0x427e, 2012}, {0x4287, 2013}, {0x4289, 2014}, {0x42aa, 2015},
	{0x42ab, 2016}, {0x42b1, 2017}, {0x42bf, 2018}, {0x42c4, 2019}, {0x42c8, 2020}, {0x42cc, 2021}, {0x42d1, 2022}, {0x42d9, 2024}, {0x42de, 2025}, {0x42e0, 2027},
	{0x43af, 2152}, {0x4437, 2155}, {0x45af, 2190}, {0x45e7, 2269}, {0x4846, 2366}, {0x4947, 2388}, {0x496b, 2511}, {0x8000, 0}, {0xfbc5, -64}, {0xfbc7, 0},
}
