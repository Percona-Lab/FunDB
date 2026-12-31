// Package js runs JavaScript.
//
// The engine is QuickJS, compiled to WebAssembly, which wazero translates to
// machine code when a script is needed for the first time. A script can reach
// nothing but the memory of its own instance and the functions of Host. The
// memory has a limit, and a script that runs for long is interrupted.
package js

import (
	"context"
	_ "embed"
	"encoding/binary"
	"errors"
	"fmt"
	"math"
	"math/rand/v2"
	"runtime"
	"sync"
	"sync/atomic"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/api"
	"github.com/tetratelabs/wazero/experimental"
	"github.com/tetratelabs/wazero/imports/wasi_snapshot_preview1"
)

//go:embed js.wasm
var code []byte

//go:embed prelude.js
var prelude []byte

const (
	pageSize  = 1 << 16
	stackSize = 700 << 10 // of the 1 MB that build.sh reserves
)

// Kind is the type of a value.
type Kind byte

// The numbers are those in wasm/shim.c.
const (
	Undefined Kind = iota
	Null
	False
	True
	Int    // I
	Float  // F
	BigInt // I
	BigUint
	String  // S
	Bytes   // S, as a DataView
	JSON    // S
	List    // L
	Big     // S, the digits of a BigInt
	Other   // S, an object as a string
	Date    // F, milliseconds since 1970
	Bytes8  // S, as a Uint8Array
	Vector  // S, as a Float32Array
	Strings // L, as a Set
)

// Value is a value of JavaScript.
type Value struct {
	Kind Kind
	I    int64
	F    float64
	S    string
	L    []Value
}

func Text(s string) Value { return Value{Kind: String, S: s} }

func Bool(b bool) Value {
	if b {
		return Value{Kind: True}
	}
	return Value{Kind: False}
}

func Number(i int64) Value {
	if int64(int32(i)) == i {
		return Value{Kind: Int, I: i}
	}
	return Value{Kind: Float, F: float64(i)}
}

func ListOf(l ...Value) Value { return Value{Kind: List, L: l} }

// IsNull reports whether v is null or undefined.
func (v Value) IsNull() bool { return v.Kind <= Null }

// Int64 returns a number as an integer.
func (v Value) Int64() int64 {
	switch v.Kind {
	case Float:
		return int64(v.F)
	case True:
		return 1
	}
	return v.I
}

func (v Value) append(b []byte) []byte {
	b = append(b, byte(v.Kind))
	switch v.Kind {
	case Int:
		b = binary.LittleEndian.AppendUint32(b, uint32(v.I))
	case Float:
		b = binary.LittleEndian.AppendUint64(b, math.Float64bits(v.F))
	case BigInt, BigUint:
		b = binary.LittleEndian.AppendUint64(b, uint64(v.I))
	case String, Bytes, JSON, Bytes8, Vector:
		b = binary.LittleEndian.AppendUint32(b, uint32(len(v.S)))
		b = append(b, v.S...)
	case List:
		b = binary.LittleEndian.AppendUint32(b, uint32(len(v.L)))
		for _, e := range v.L {
			b = e.append(b)
		}
	case Date:
		b = Value{Kind: Float, F: v.F}.append(b)
	case Strings:
		b = Value{Kind: List, L: v.L}.append(b)
	}
	return b
}

var errEncoding = errors.New("the script engine returned something unreadable")

// read decodes a value and returns what comes after it.
func read(b []byte) (v Value, rest []byte, err error) {
	if len(b) == 0 {
		return v, nil, errEncoding
	}
	v.Kind, b = Kind(b[0]), b[1:]
	need := map[Kind]int{Int: 4, Float: 8, String: 4, Bytes: 4, JSON: 4, List: 4, Big: 4, Other: 4}[v.Kind]
	if len(b) < need {
		return v, nil, errEncoding
	}
	switch v.Kind {
	case Int:
		v.I = int64(int32(binary.LittleEndian.Uint32(b)))
	case Float:
		v.F = math.Float64frombits(binary.LittleEndian.Uint64(b))
	case String, Bytes, JSON, Big, Other:
		n := int(binary.LittleEndian.Uint32(b))
		if len(b)-4 < n {
			return v, nil, errEncoding
		}
		v.S, b = string(b[4:4+n]), b[n:]
	case List:
		n := int(binary.LittleEndian.Uint32(b))
		b = b[4:]
		if n > len(b) {
			return v, nil, errEncoding
		}
		v.L = make([]Value, n)
		for i := range v.L {
			if v.L[i], b, err = read(b); err != nil {
				return v, nil, err
			}
		}
		return v, b, nil
	}
	return v, b[need:], nil
}

// Error is an exception that a script did not catch.
type Error struct {
	Text  string // the value as a string, such as "Error: message"
	Stack string // of an Error
	// Code, State and Message are those of an error of SQL.
	Code    uint16
	State   string
	Message string
}

func (e *Error) Error() string { return e.Text }

// ErrInterrupted is what a call returns that Host.Interrupted has ended.
var ErrInterrupted = errors.New("the script was interrupted")

// ErrBroken is what a call returns after which the instance cannot be used
// any more.
var ErrBroken = errors.New("the script engine ran out of memory")

var errFull = &Error{Text: "Memory limit exceeded."}

// Host is what scripts can use of the server.
type Host interface {
	// Interrupted is called from time to time while a script runs, and ends it by
	// returning true.
	Interrupted() bool
	// Call does what the prelude asks for. An error becomes an exception.
	Call(op int, args []Value) (Value, error)
}

// Room is asked for memory, and told when it is given back with a negative number.
type Room func(bytes int64) bool

// image is the memory of an instance that is ready to run scripts.
type image struct {
	runtime wazero.Runtime
	module  wazero.CompiledModule
	size    uint32
	pages   map[uint32][]byte // without those that have only zeros
}

var (
	prepared image
	prepare  sync.Once
	failed   error
)

type instanceKey struct{}

// ready translates the engine and starts it once. That takes some tenths of a
// second, so it is done when the first script is needed.
func ready() (*image, error) {
	prepare.Do(func() { failed = prepared.make() })
	return &prepared, failed
}

func (m *image) make() error {
	ctx := experimental.WithCompilationWorkers(context.Background(), max(runtime.GOMAXPROCS(0)/2, 1))
	m.runtime = wazero.NewRuntimeWithConfig(ctx, wazero.NewRuntimeConfig())
	if _, err := wasi_snapshot_preview1.Instantiate(ctx, m.runtime); err != nil {
		return err
	}
	of := func(ctx context.Context) *Instance { return ctx.Value(instanceKey{}).(*Instance) }
	_, err := m.runtime.NewHostModuleBuilder("server").
		NewFunctionBuilder().WithGoModuleFunction(api.GoModuleFunc(func(ctx context.Context, _ api.Module, stack []uint64) {
		stack[0] = of(ctx).call(int(int32(stack[0])), uint32(stack[1]), uint32(stack[2]))
	}), []api.ValueType{api.ValueTypeI32, api.ValueTypeI32, api.ValueTypeI32}, []api.ValueType{api.ValueTypeI32}).Export("call").
		NewFunctionBuilder().WithGoModuleFunction(api.GoModuleFunc(func(ctx context.Context, _ api.Module, stack []uint64) {
		stack[0] = 0
		if of(ctx).host.Interrupted() {
			stack[0] = 1
		}
	}), nil, []api.ValueType{api.ValueTypeI32}).Export("interrupted").
		Instantiate(ctx)
	if err != nil {
		return err
	}
	if m.module, err = m.runtime.CompileModule(ctx, code); err != nil {
		return err
	}
	i, err := m.instantiate(0, nobody{}, func(int64) bool { return true })
	if err != nil {
		return err
	}
	defer i.Close()
	if err := i.exchange(prelude); err != nil {
		return err
	}
	if status, err := i.run(&i.of[0].start, stackSize); err != nil {
		return err
	} else if status != 0 {
		v, _ := i.result()
		return fmt.Errorf("the prelude for scripts fails: %s", v.S)
	}
	m.size = i.memory.Size()
	m.pages = map[uint32][]byte{}
	const part = 4096
	all, _ := i.memory.Read(0, m.size)
	for at := uint32(0); at < m.size; at += part {
		p := all[at : at+part]
		for _, b := range p {
			if b != 0 {
				m.pages[at] = append([]byte(nil), p...)
				break
			}
		}
	}
	return nil
}

type nobody struct{}

func (nobody) Interrupted() bool                { return false }
func (nobody) Call(int, []Value) (Value, error) { return Value{}, nil }

// Instance is one context with its global object. Only one goroutine may use
// it at a time. Host.Call may use it again.
type Instance struct {
	host   Host
	module api.Module
	memory api.Memory
	ctx    context.Context
	of     []*exports // one for each level of calls within calls
	level  int
	broken bool
}

// exports are the functions of the module. Each keeps a stack, so that it
// cannot be called again while it runs.
type exports struct {
	module                                                                             api.Module
	exchange, result, resultSize, start, wake, evaluate, forget, invoke, used, collect fn
	stack                                                                              [3]uint64
}

type fn struct {
	name string
	f    api.Function
}

func exportsOf(m api.Module) *exports {
	return &exports{module: m, exchange: fn{name: "exchange"}, result: fn{name: "result"}, resultSize: fn{name: "resultSize"}, start: fn{name: "start"},
		wake: fn{name: "wake"}, evaluate: fn{name: "evaluate"}, forget: fn{name: "forget"}, invoke: fn{name: "invoke"}, used: fn{name: "used"}, collect: fn{name: "collect"}}
}

// linear is the memory of an instance.
type linear struct {
	room  Room
	bytes []byte
	most  uint64
}

func (l *linear) Reallocate(size uint64) []byte {
	if size > l.most {
		return nil
	}
	if size > uint64(cap(l.bytes)) {
		// It doubles, so that a script that takes more and more does not copy all too often.
		room := min(max(size, 2*uint64(cap(l.bytes))), l.most)
		if cap(l.bytes) == 0 {
			room = size
		}
		if !l.room(int64(room) - int64(cap(l.bytes))) {
			return nil
		}
		b := make([]byte, size, room)
		copy(b, l.bytes)
		l.bytes = b
	}
	l.bytes = l.bytes[:size]
	return l.bytes
}

func (l *linear) Free() {
	l.room(-int64(cap(l.bytes)))
	l.bytes = nil
}

func (m *image) instantiate(limit int64, host Host, room Room) (*Instance, error) {
	i := &Instance{host: host}
	most := uint64(1 << 32)
	if limit > 0 {
		// The limit is for objects. The allocator needs some more for gaps between them.
		most = min(uint64(m.size)+uint64(limit)+uint64(limit)/4+1<<20, most) &^ (pageSize - 1)
	}
	refused := false
	ctx := experimental.WithMemoryAllocator(context.Background(), experimental.MemoryAllocatorFunc(func(_, _ uint64) experimental.LinearMemory {
		return &linear{most: most, room: func(n int64) bool {
			ok := room(n)
			refused = refused || !ok
			return ok
		}}
	}))
	i.ctx = context.WithValue(context.Background(), instanceKey{}, i)
	var err error
	func() {
		defer func() {
			if r := recover(); r != nil { // there is no memory for the first pages
				err = ErrBroken
			}
		}()
		i.module, err = m.runtime.InstantiateModule(context.WithValue(ctx, instanceKey{}, i), m.module,
			wazero.NewModuleConfig().WithName("").WithSysWalltime().WithSysNanotime())
	}()
	if err != nil {
		if refused {
			err = ErrBroken
		}
		return nil, err
	}
	i.memory = i.module.Memory()
	i.of = []*exports{exportsOf(i.module)}
	live.Add(1)
	return i, nil
}

var live atomic.Int64

// Live is the number of instances.
func Live() int64 { return live.Load() }

// New returns an instance whose scripts can have limit bytes. room is asked for all memory
// that it takes.
func New(limit int64, host Host, room Room) (*Instance, error) {
	m, err := ready()
	if err != nil {
		return nil, err
	}
	i, err := m.instantiate(limit, host, room)
	if err != nil {
		return nil, err
	}
	if have := i.memory.Size(); have < m.size {
		if _, ok := i.memory.Grow((m.size - have) / pageSize); !ok {
			i.Close()
			return nil, ErrBroken
		}
	}
	for at, p := range m.pages {
		i.memory.Write(at, p)
	}
	if _, err := i.run(&i.of[0].wake, rand.Uint64(), uint64(uint32(min(limit, math.MaxUint32)))); err != nil {
		i.Close()
		return nil, err
	}
	return i, nil
}

// Close gives the memory back.
func (i *Instance) Close() {
	if i.module != nil {
		_ = i.module.Close(i.ctx)
		i.module = nil
		live.Add(-1)
	}
}

// Broken reports whether the instance cannot be used any more.
func (i *Instance) Broken() bool { return i.broken }

// Size is how much memory it has.
func (i *Instance) Size() int64 {
	if i.module == nil {
		return 0
	}
	return int64(i.memory.Size())
}

func (i *Instance) run(f *fn, args ...uint64) (uint64, error) {
	if i.broken {
		return 0, ErrBroken
	}
	e := i.of[i.level]
	if f.f == nil {
		f.f = e.module.ExportedFunction(f.name)
	}
	copy(e.stack[:], args)
	if err := f.f.CallWithStack(i.ctx, e.stack[:]); err != nil {
		// The module has trapped, and nothing is known about the state it is in.
		i.broken = true
		return 0, fmt.Errorf("%w: %v", ErrBroken, err)
	}
	return e.stack[0], nil
}

// exchange puts b where the module reads it.
func (i *Instance) exchange(b []byte) error {
	at, err := i.run(&i.of[i.level].exchange, uint64(len(b)))
	if err != nil {
		return err
	}
	if at == 0 || !i.memory.Write(uint32(at), b) {
		return errFull
	}
	return nil
}

func (i *Instance) result() (Value, error) {
	e := i.of[i.level]
	at, err := i.run(&e.result)
	if err != nil {
		return Value{}, err
	}
	size, err := i.run(&e.resultSize)
	if err != nil || size == 0 {
		return Value{}, err
	}
	b, ok := i.memory.Read(uint32(at), uint32(size))
	if !ok {
		return Value{}, errEncoding
	}
	v, _, err := read(b)
	return v, err
}

// outcome returns the result of a call with a status, which are those of
// wasm/shim.c.
func (i *Instance) outcome(status uint64, err error) (Value, error) {
	if err != nil {
		return Value{}, err
	}
	switch status {
	case 0:
		return i.result()
	case 1:
		v, err := i.result()
		if err != nil || len(v.L) < 5 {
			return Value{}, errors.Join(err, errEncoding)
		}
		l := v.L
		return Value{}, &Error{Text: l[0].S, Stack: l[1].S, Code: uint16(l[2].Int64()), State: l[3].S, Message: l[4].S}
	case 2:
		return Value{}, ErrInterrupted
	case 4:
		return Value{}, errFull
	}
	i.broken = true
	return Value{}, ErrBroken
}

func flag(b bool) uint64 {
	if b {
		return 1
	}
	return 0
}

func (i *Instance) evaluate(name, text string, module, keep bool) (Value, error) {
	if err := i.exchange(append(append([]byte(name), 0), text...)); err != nil {
		return Value{}, err
	}
	return i.outcome(i.run(&i.of[i.level].evaluate, flag(module), flag(keep)))
}

// Check parses a script or module. name is what stack traces call it.
func (i *Instance) Check(name, text string, module bool) error {
	_, err := i.evaluate(name, text, module, false)
	return err
}

// Function evaluates a script whose value is a function.
func (i *Instance) Function(name, text string) (id int, err error) {
	v, err := i.evaluate(name, text, false, true)
	return int(v.I), err
}

// Forget frees a function.
func (i *Instance) Forget(id int) error {
	_, err := i.run(&i.of[i.level].forget, uint64(id))
	return err
}

// Forms tell how a result is returned.
const (
	Plain     = 0   // objects as strings
	Binary    = 'b' // the same, but binary data as it is
	AsJSON    = 'j' // as JSON
	Converted = 'c' // objects as a list of their kind and value, see prelude.js
	ForJSON   = 'J' // everything as such a list, or null
)

// Invoke calls a function. The result has the form form[0]. With more forms the
// function returns an array, and each element has its own. With async, the
// result is a promise, whose value is wanted.
func (i *Instance) Invoke(id int, args []Value, form []byte, async bool) (Value, error) {
	b := make([]byte, 0, 64)
	b = append(b, form...)
	b = Value{Kind: List, L: args}.append(b)
	if err := i.exchange(b); err != nil {
		return Value{}, err
	}
	return i.outcome(i.run(&i.of[i.level].invoke, uint64(id), flag(async), uint64(len(form)-1)))
}

// Used returns the bytes in use by objects, and their number.
func (i *Instance) Used() (bytes, objects int64) {
	n, err := i.run(&i.of[i.level].used)
	if err != nil {
		return 0, 0
	}
	return int64(n >> 24), int64(n & 0xffffff)
}

// call passes on what a script wants from the server.
func (i *Instance) call(op int, at, size uint32) uint64 {
	b, _ := i.memory.Read(at, size)
	args, _, err := read(b)
	i.level++
	if i.level == len(i.of) {
		i.of = append(i.of, exportsOf(i.module))
	}
	defer func() { i.level-- }()
	var v Value
	if err == nil {
		v, err = i.host.Call(op, args.L)
	}
	status := uint64(0)
	if err != nil {
		v, status = Text(err.Error()), 1
	}
	if err := i.exchange(v.append(nil)); err != nil {
		status = 1
		_ = i.exchange(Text("Memory limit exceeded.").append(nil))
	}
	return status
}
