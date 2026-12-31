package js

import (
	"errors"
	"fmt"
	"strings"
	"testing"
	"time"
)

type host struct {
	until time.Time
	calls []string
	call  func(op int, args []Value) (Value, error)
}

func (h *host) Interrupted() bool { return !h.until.IsZero() && time.Now().After(h.until) }
func (h *host) Call(op int, args []Value) (Value, error) {
	h.calls = append(h.calls, fmt.Sprint(op, args))
	if h.call != nil {
		return h.call(op, args)
	}
	return Value{}, nil
}

func start(t testing.TB, limit int64, h *host) *Instance {
	t.Helper()
	i, err := New(limit, h, func(int64) bool { return true })
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(i.Close)
	return i
}

func eval(i *Instance, body string, args ...Value) (Value, error) {
	f, err := i.Function("test", `"use strict";(a,b)=>{`+body+"\n}")
	if err != nil {
		return Value{}, err
	}
	defer func() { _ = i.Forget(f) }()
	return i.Invoke(f, args, []byte{Plain}, false)
}

func TestValues(t *testing.T) {
	i := start(t, 8<<20, &host{})
	for _, c := range []struct {
		body string
		arg  Value
		want string
	}{
		{"return a+1", Number(41), "{4 42 0  []}"},
		{"return a+1", Value{Kind: Float, F: 1.5}, "{5 0 2.5  []}"},
		{"return typeof a + a", Value{Kind: BigInt, I: 1 << 60}, "{8 0 0 bigint1152921504606846976 []}"},
		{"return a", Value{Kind: BigUint, I: -1}, "{12 0 0 18446744073709551615 []}"},
		{"return a+'ß€😀'", Text("x\x00y"), "{8 0 0 x\x00yß€😀 []}"},
		{"return a.b[1]", Value{Kind: JSON, S: `{"b":[1,true]}`}, "{3 0 0  []}"},
		{"return a.getUint8(1)", Value{Kind: Bytes, S: "\x01\xff"}, "{4 255 0  []}"},
		{"return a", Value{Kind: Bytes, S: "\x01\xff"}, "{13 0 0 [object DataView] []}"},
		{"return new Uint8Array(a.buffer,1)", Value{Kind: Bytes, S: "\x01\xff"}, "{13 0 0 255 []}"},
		{"return a.toISOString()", Value{Kind: Date, F: 0}, "{8 0 0 1970-01-01T00:00:00.000Z []}"},
		{"return a.has('y')", Value{Kind: Strings, L: []Value{Text("x"), Text("y")}}, "{3 0 0  []}"},
		{"return a[1]", Value{Kind: Vector, S: "\x00\x00\x00\x00\x00\x00\x80\x3f"}, "{5 0 1  []}"},
		{"return {}", Value{}, "{13 0 0 [object Object] []}"},
		{"return", Value{}, "{0 0 0  []}"},
		{"return null", Value{}, "{1 0 0  []}"},
		{"return Math.random()<1 && Math.random()!=Math.random()", Value{}, "{3 0 0  []}"},
	} {
		if v, err := eval(i, c.body, c.arg); err != nil || fmt.Sprint(v) != c.want {
			t.Errorf("%s: %v %v, want %s", c.body, v, err, c.want)
		}
	}
}

func TestExceptions(t *testing.T) {
	for body, want := range map[string]string{
		"throw new Error('boom')":                "Error: boom",
		"throw 'text'":                           "text",
		"throw null":                             "null",
		"throw {a:1}":                            "[object Object]",
		"return x":                               "ReferenceError: x is not defined",
		"return 1 +":                             "SyntaxError: ",
		"let a":                                  "SyntaxError: ",
		"function f(){return f()+1}; return f()": "RangeError: Maximum call stack size exceeded",
		"let s='x'; for(;;)s+=s":                 "",
		"const l=[]; for(;;)l.push({a:1})":       "Memory limit exceeded.",
		"return new Uint8Array(1e8)":             "Memory limit exceeded.",
		"return arguments":                       "ReferenceError: arguments is not defined",
		"Object.defineProperty(Error.prototype,'toString',{value(){throw 1}}); try{throw new Error}finally{}": "[object Error]",
	} {
		i := start(t, 8<<20, &host{})
		_, err := eval(i, body)
		var e *Error
		if !errors.As(err, &e) || !strings.HasPrefix(e.Text, want) {
			t.Errorf("%s: %v, want %s", body, err, want)
		}
		if v, err := eval(i, "return 7"); err != nil || v.I != 7 {
			t.Error(body, v, err)
		}
	}
}

// TestInterrupted runs what takes for ever, which has to end soon.
func TestInterrupted(t *testing.T) {
	for _, body := range []string{
		"for(;;);",
		"while(true){try{for(;;);}catch(e){}finally{continue}}",
		"/(a*)*$/.test('a'.repeat(40)+'b')",
		"/^(([a-z])+.)+[A-Z]([a-z])+$/.test('a'.repeat(60))",
		"Array.prototype.indexOf.call({length:2**53-1},1)",
		"Array.prototype.fill.call(new Proxy({length:2**53-1},{set(){return true}}),1)",
		"Array.prototype.reverse.call({length:2**53-1})",
		"[].concat.call({length:2**53-1,[Symbol.isConcatSpreadable]:true})",
		"Array.from({length:2**32-1})",
		"new Array(2**32-1).sort()",
		"new Array(2**32-1).join('')",
		"Array.prototype.includes.call(new Array(2**32-1),5)",
		"JSON.stringify(new Array(2**32-1))",
		"let x=3n; for(;;) x=x*x",
		"let x=(1n<<65000n)-1n; for(;;) x.toString()",
		"let x=(1n<<65000n)-1n; for(;;) BigInt(x.toString())",
		"let x=(1n<<65000n)-1n; for(;;) (x-1n)**1n/((1n<<32500n)-1n)",
		"Promise.resolve().then(function f(){return Promise.resolve().then(f)})",
		"new Function('for(;;);')()",
	} {
		h := &host{}
		i := start(t, 8<<20, h)
		begin := time.Now()
		h.until = begin.Add(100 * time.Millisecond)
		_, err := eval(i, body)
		took := time.Since(begin)
		t.Logf("%-90s %-10v %v", body, took.Round(time.Millisecond), err)
		if took > 3*time.Second {
			t.Errorf("%s took %v", body, took)
		}
		if h.until = (time.Time{}); !i.Broken() {
			if v, err := eval(i, "return 7"); err != nil || v.I != 7 {
				t.Errorf("after %s: %v %v", body, v, err)
			}
		}
	}
}

func TestConsole(t *testing.T) {
	h := &host{}
	i := start(t, 8<<20, h)
	if _, err := eval(i, `console.log("a",1,{},[1],null,undefined,true,Symbol("q"),new Date(0),new Map,/x/,new Error("e"));console.group("g");console.warn("%s %d %i %f %o %O %c %% %z","s",12.7,"12",1.5,{},[],"css","extra");console.count();console.assert(false,"no %d",1)`); err != nil {
		t.Fatal(err)
	}
	for _, c := range h.calls {
		t.Log(c)
	}
}

func TestSmallRoom(t *testing.T) {
	left := int64(3 << 20)
	i, err := New(64<<20, &host{}, func(n int64) bool {
		if n > left {
			return false
		}
		left -= n
		return true
	})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := eval(i, "const l=[]; for(;;)l.push({a:1})"); err == nil {
		t.Error("no error")
	} else {
		t.Log(err)
	}
	i.Close()
	if left != 3<<20 {
		t.Errorf("%d bytes were not given back", 3<<20-left)
	}
	if _, err := New(64<<20, &host{}, func(n int64) bool { return false }); !errors.Is(err, ErrBroken) {
		t.Error(err)
	}
}

func BenchmarkInstance(b *testing.B) {
	for b.Loop() {
		i, err := New(8<<20, &host{}, func(int64) bool { return true })
		if err != nil {
			b.Fatal(err)
		}
		i.Close()
	}
}

func BenchmarkInvoke(b *testing.B) {
	i := start(b, 8<<20, &host{})
	f, err := i.Function("f", "(a)=>a+1")
	if err != nil {
		b.Fatal(err)
	}
	for b.Loop() {
		if _, err := i.Invoke(f, []Value{Number(1)}, []byte{Plain}, false); err != nil {
			b.Fatal(err)
		}
	}
}
