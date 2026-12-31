package geo

import (
	"strconv"
	"strings"
)

const hashDigits = "0123456789bcdefghjkmnpqrstuvwxyz"

// Geohash returns the geohash of a position in degrees. It ends after length characters,
// or before if the position is exactly the middle of what the characters say.
func Geohash(lon, lat float64, length int) string {
	west, east, south, north := -180.0, 180.0, -90.0, 90.0
	var b strings.Builder
	even := true
	for b.Len() < length {
		digit := 0
		x, y := 0.0, 0.0
		for range 5 {
			x, y = (west+east)/2, (south+north)/2
			digit <<= 1
			if even {
				if lon >= x {
					west = x
					digit |= 1
				} else {
					east = x
				}
			} else if lat >= y {
				south = y
				digit |= 1
			} else {
				north = y
			}
			even = !even
		}
		b.WriteByte(hashDigits[digit])
		if (west+east)/2 == lon && (south+north)/2 == lat {
			break
		}
	}
	return b.String()
}

// Unhash returns the position of a geohash with as many decimals as its length justifies.
func Unhash(s string) (p Point, ok bool) {
	west, east, south, north := -180.0, 180.0, -90.0, 90.0
	even := true
	if s == "" {
		return p, false
	}
	for i := range len(s) {
		c := s[i]
		if c >= 'A' && c <= 'Z' {
			c |= 0x20
		}
		digit := strings.IndexByte(hashDigits, c)
		if digit < 0 {
			return p, false
		}
		for bit := 16; bit > 0; bit >>= 1 {
			lo, hi := &south, &north
			if even {
				lo, hi = &west, &east
			}
			if mid := (*lo + *hi) / 2; digit&bit != 0 {
				*lo = mid
			} else {
				*hi = mid
			}
			even = !even
		}
	}
	return Point{within(west, east), within(south, north)}, true
}

// within returns the middle of a range, rounded as far as the range allows it.
func within(lo, hi float64) float64 {
	x := (lo + hi) / 2
	decimals := 0
	if e := (hi - lo) / 2; e > 0 {
		for ; e <= 0.1 && decimals <= 15; decimals++ {
			e *= 10
		}
	}
	for ; decimals <= 15; decimals++ {
		r, _ := strconv.ParseFloat(strconv.FormatFloat(x, 'f', decimals, 64), 64)
		if r >= lo && r <= hi {
			return r + 0
		}
	}
	return x
}
