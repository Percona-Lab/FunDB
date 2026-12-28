package store

import (
	"cmp"
	"fmt"
	"math"
	"strconv"
)

// Kind is the runtime type of a Value.
type Kind uint8

const (
	Null   Kind = iota
	Int         // signed 64-bit integer
	Uint        // unsigned 64-bit integer
	String      // UTF-8 text
)

// Value is a single SQL value.
type Value struct {
	K Kind   `json:"k"`
	N uint64 `json:"n,omitempty"` // Int (two's complement) or Uint
	S string `json:"s,omitempty"`
}

func IntValue(i int64) Value     { return Value{K: Int, N: uint64(i)} }
func UintValue(u uint64) Value   { return Value{K: Uint, N: u} }
func StringValue(s string) Value { return Value{K: String, S: s} }

func (v Value) IsNull() bool    { return v.K == Null }
func (v Value) IsInteger() bool { return v.K == Int || v.K == Uint }
func (v Value) Int() int64      { return int64(v.N) }

func (v Value) String() string {
	switch v.K {
	case Int:
		return strconv.FormatInt(int64(v.N), 10)
	case Uint:
		return strconv.FormatUint(v.N, 10)
	case String:
		return v.S
	}
	return "NULL"
}

func (v Value) negative() bool { return v.K == Int && int64(v.N) < 0 }

// CompareInt orders two integer values, whatever their signedness.
func CompareInt(a, b Value) int {
	switch {
	case a.negative() && b.negative():
		return cmp.Compare(int64(a.N), int64(b.N))
	case a.negative():
		return -1
	case b.negative():
		return 1
	}
	return cmp.Compare(a.N, b.N)
}

// tupleElement converts v for the FoundationDB tuple layer, which orders
// integers numerically regardless of signedness and sorts NULL first.
func (v Value) tupleElement() any {
	switch v.K {
	case Int:
		return int64(v.N)
	case Uint:
		return v.N
	case String:
		return v.S
	}
	return nil
}

// valueFromTuple reverses tupleElement for a column's declared signedness.
func valueFromTuple(e any, unsigned bool) (Value, error) {
	switch x := e.(type) {
	case nil:
		return Value{}, nil
	case int64:
		if unsigned {
			if x < 0 {
				return Value{}, fmt.Errorf("negative key %d in unsigned column", x)
			}
			return UintValue(uint64(x)), nil
		}
		return IntValue(x), nil
	case uint64:
		if !unsigned && x > math.MaxInt64 {
			return Value{}, fmt.Errorf("key %d overflows signed column", x)
		}
		if unsigned {
			return UintValue(x), nil
		}
		return IntValue(int64(x)), nil
	case string:
		return StringValue(x), nil
	}
	return Value{}, fmt.Errorf("unexpected key element %T", e)
}
