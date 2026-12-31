// The interface between the server and QuickJS. A module instance holds one
// runtime with one context.
//
// Values cross the border as bytes: a tag and what follows it. Lists of them
// carry the arguments of a call, its results, and the rows of a query.

#include <math.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "quickjs.h"

#define EXPORT(name) __attribute__((export_name(#name)))
#define IMPORT(name) __attribute__((import_module("server"), import_name(#name)))

enum {
    tUndefined, tNull, tFalse, tTrue, tInt, tFloat, tBigInt, tBigUint,
    tString, tBytes, tJSON, tList, tBig, tOther,
    tDate, tBytes8, tVector, tSet
};

enum { sOK, sThrown, sInterrupted, sBroken, sFull };

// server_call asks the server for something. The arguments are in the
// exchange buffer, and so is the reply. It returns 0, or 1 if the reply is to
// be thrown.
IMPORT(call) extern int server_call(int op, const uint8_t *args, int size);
IMPORT(interrupted) extern int server_interrupted(void);

extern int js_out_of_memory;

static JSRuntime *rt;
static JSContext *ctx;
static JSValue describe = JS_UNDEFINED, convert = JS_UNDEFINED, toJSON = JS_UNDEFINED;

enum { cDataView, cUint8Array, cFloat32Array, cDate, cSet, constructors };
static const char *const constructorNames[] = {"DataView", "Uint8Array", "Float32Array", "Date", "Set"};
static JSValue constructor[constructors];
static JSValue *functions;
static int functionCount, functionRoom;
static uint64_t randomState;
static size_t limit;
static int stopped;

typedef struct {
    uint8_t *p;
    size_t size, room;
    int failed;
} buffer;

static buffer in, out;

static int reserve(buffer *b, size_t more) {
    if (b->size + more <= b->room)
        return 1;
    size_t room = b->room * 2 > b->size + more ? b->room * 2 : b->size + more;
    if (limit && room > limit) {
        b->failed = 1;
        return 0;
    }
    uint8_t *p = realloc(b->p, room);
    if (!p) {
        b->failed = 1;
        return 0;
    }
    b->p = p;
    b->room = room;
    return 1;
}

static void put(buffer *b, const void *p, size_t n) {
    if (reserve(b, n)) {
        memcpy(b->p + b->size, p, n);
        b->size += n;
    }
}

static void put8(buffer *b, uint8_t v) { put(b, &v, 1); }
static void put32(buffer *b, uint32_t v) { put(b, &v, 4); }

static void putString(buffer *b, uint8_t tag, JSValueConst v) {
    size_t n;
    const char *s = JS_ToCStringLen(ctx, &n, v);
    if (!s) {
        b->failed = 2;
        return;
    }
    put8(b, tag);
    put32(b, n);
    put(b, s, n);
    JS_FreeCString(ctx, s);
}

static uint8_t *bytesOf(JSValueConst v, size_t *n) {
    if (JS_IsArrayBuffer(v))
        return JS_GetArrayBuffer(ctx, n, v);
    size_t offset = 0, length = 0, whole;
    JSValue b = JS_UNDEFINED;
    if (JS_GetTypedArrayType(v) >= 0) {
        b = JS_GetTypedArrayBuffer(ctx, v, &offset, &length, NULL);
    } else if (JS_IsDataView(v)) {
        JSValue o = JS_GetPropertyStr(ctx, v, "byteOffset");
        JSValue l = JS_GetPropertyStr(ctx, v, "byteLength");
        uint32_t a = 0, c = 0;
        if (JS_ToUint32(ctx, &a, o) == 0 && JS_ToUint32(ctx, &c, l) == 0) {
            offset = a;
            length = c;
            b = JS_GetPropertyStr(ctx, v, "buffer");
        }
    }
    uint8_t *p = JS_IsArrayBuffer(b) ? JS_GetArrayBuffer(ctx, &whole, b) : NULL;
    JS_FreeValue(ctx, b); // which v keeps
    if (!p || offset + length > whole)
        return NULL;
    *n = length;
    return p + offset;
}

// encode writes a value. how is 'j' to write objects as JSON, 'l' to write
// arrays as lists, 'b' to keep binary data, 'c' and 'J' to have a script convert
// objects, or all for JSON, to such lists, and otherwise 0, for which objects
// become strings.
static void encode(buffer *b, JSValueConst v, char how, int depth) {
    if (how == 'J' || how == 'c' && (JS_IsObject(v) || JS_IsSymbol(v))) {
        JSValue l = JS_Call(ctx, how == 'c' ? convert : toJSON, JS_UNDEFINED, 1, &v);
        if (JS_IsException(l))
            b->failed = 2;
        else
            encode(b, l, 'l', 0);
        JS_FreeValue(ctx, l);
        return;
    }
    if (how == 'j' && !JS_IsUndefined(v) && !JS_IsNull(v)) {
        JSValue s = JS_JSONStringify(ctx, v, JS_UNDEFINED, JS_UNDEFINED);
        if (JS_IsException(s))
            b->failed = 2;
        else if (JS_IsUndefined(s))
            put8(b, tNull);
        else
            putString(b, tJSON, s);
        JS_FreeValue(ctx, s);
        return;
    }
    switch (JS_VALUE_GET_NORM_TAG(v)) {
    case JS_TAG_UNDEFINED:
        put8(b, tUndefined);
        return;
    case JS_TAG_NULL:
        put8(b, tNull);
        return;
    case JS_TAG_BOOL:
        put8(b, JS_VALUE_GET_BOOL(v) ? tTrue : tFalse);
        return;
    case JS_TAG_INT:
        put8(b, tInt);
        put32(b, JS_VALUE_GET_INT(v));
        return;
    case JS_TAG_FLOAT64: {
        double d = JS_VALUE_GET_FLOAT64(v);
        put8(b, tFloat);
        put(b, &d, 8);
        return;
    }
    case JS_TAG_SHORT_BIG_INT:
    case JS_TAG_BIG_INT:
        putString(b, tBig, v);
        return;
    case JS_TAG_STRING:
    case JS_TAG_STRING_ROPE:
        putString(b, tString, v);
        return;
    case JS_TAG_OBJECT: {
        size_t n;
        uint8_t *p = how ? bytesOf(v, &n) : NULL;
        if (p) {
            put8(b, tBytes);
            put32(b, n);
            put(b, p, n);
            return;
        }
        if (how == 'l' && JS_IsArray(v) && depth < 8) {
            int64_t count;
            if (JS_GetLength(ctx, v, &count) < 0 || count > 1 << 24) {
                b->failed = 2;
                return;
            }
            put8(b, tList);
            put32(b, count);
            for (int64_t i = 0; i < count && !b->failed; i++) {
                JSValue e = JS_GetPropertyInt64(ctx, v, i);
                if (JS_IsException(e))
                    b->failed = 2;
                else
                    encode(b, e, 'l', depth + 1);
                JS_FreeValue(ctx, e);
            }
            return;
        }
    }
    }
    putString(b, tOther, v);
}

typedef struct {
    const uint8_t *p, *end;
} reader;

static uint32_t get32(reader *r) {
    uint32_t v = 0;
    if (r->end - r->p >= 4)
        memcpy(&v, r->p, 4);
    r->p += 4;
    return v;
}

// make calls a constructor with one argument, which it frees.
static JSValue make(int c, JSValue arg) {
    if (JS_IsException(arg))
        return arg;
    JSValue v = JS_CallConstructor(ctx, constructor[c], 1, (JSValueConst *)&arg);
    JS_FreeValue(ctx, arg);
    return v;
}

static JSValue decode(reader *r) {
    if (r->p >= r->end)
        return JS_UNDEFINED;
    int tag = *r->p++;
    switch (tag) {
    case tNull:
        return JS_NULL;
    case tFalse:
        return JS_FALSE;
    case tTrue:
        return JS_TRUE;
    case tInt:
        return JS_NewInt32(ctx, get32(r));
    case tFloat: {
        double d;
        memcpy(&d, r->p, 8);
        r->p += 8;
        return JS_NewFloat64(ctx, d);
    }
    case tBigInt: {
        int64_t v;
        memcpy(&v, r->p, 8);
        r->p += 8;
        return JS_NewBigInt64(ctx, v);
    }
    case tBigUint: {
        uint64_t v;
        memcpy(&v, r->p, 8);
        r->p += 8;
        return JS_NewBigUint64(ctx, v);
    }
    case tString:
    case tBytes:
    case tBytes8:
    case tVector:
    case tJSON: {
        uint32_t n = get32(r);
        const char *s = (const char *)r->p;
        r->p += n;
        if (tag == tString)
            return JS_NewStringLen(ctx, s, n);
        if (tag == tJSON) {
            // The parser wants a zero after the text.
            char *z = js_malloc(ctx, n + 1);
            if (!z)
                return JS_EXCEPTION;
            memcpy(z, s, n);
            z[n] = 0;
            JSValue v = JS_ParseJSON(ctx, z, n, "<json>");
            js_free(ctx, z);
            return v;
        }
        return make(tag == tBytes ? cDataView : tag == tBytes8 ? cUint8Array : cFloat32Array,
                    JS_NewArrayBufferCopy(ctx, (const uint8_t *)s, n));
    }
    case tDate:
        return make(cDate, decode(r));
    case tSet:
        return make(cSet, decode(r));
    case tList: {
        uint32_t n = get32(r);
        JSValue a = JS_NewArray(ctx);
        for (uint32_t i = 0; i < n && !JS_IsException(a); i++) {
            JSValue v = decode(r);
            if (JS_IsException(v) || JS_DefinePropertyValueUint32(ctx, a, i, v, JS_PROP_C_W_E) < 0) {
                JS_FreeValue(ctx, a);
                return JS_EXCEPTION;
            }
        }
        return a;
    }
    }
    return JS_UNDEFINED;
}

// fail writes what is known about the pending exception.
static int fail(void) {
    JSValue e = JS_GetException(ctx);
    out.size = out.failed = 0;
    if (stopped) {
        JS_FreeValue(ctx, e);
        return sInterrupted;
    }
    if (JS_IsNull(e) && js_out_of_memory) // there was none for an error either
        return sFull;
    JS_SetMemoryLimit(rt, 0); // it takes a little to describe that memory is short
    int status = sThrown;
    JSValue d = JS_Call(ctx, describe, JS_UNDEFINED, 1, (JSValueConst *)&e);
    if (JS_IsException(d))
        JS_FreeValue(ctx, JS_GetException(ctx));
    else
        encode(&out, d, 'l', 0);
    if (JS_IsException(d) || out.failed) {
        out.size = out.failed = 0;
        status = stopped ? sInterrupted : sBroken;
    }
    JS_FreeValue(ctx, d);
    JS_FreeValue(ctx, e);
    JS_SetMemoryLimit(rt, limit);
    return status;
}

static int onInterrupt(JSContext *c, void *opaque) {
    if (!stopped)
        stopped = server_interrupted();
    return stopped;
}

// native calls the server: op, arguments...
static JSValue native(JSContext *c, JSValueConst self, int argc, JSValueConst *argv) {
    int op = 0;
    if (argc < 1 || JS_ToInt32(ctx, &op, argv[0]))
        return JS_EXCEPTION;
    buffer b = {0};
    put8(&b, tList);
    put32(&b, argc - 1);
    for (int i = 1; i < argc && !b.failed; i++)
        encode(&b, argv[i], 'l', 0);
    if (b.failed) {
        free(b.p);
        return b.failed == 2 ? JS_EXCEPTION : JS_ThrowOutOfMemory(ctx);
    }
    int status = server_call(op, b.p, b.size);
    free(b.p);
    if (onInterrupt(ctx, NULL)) {
        JSValue e = JS_NewError(ctx);
        JS_SetUncatchableError(ctx, e);
        return JS_Throw(ctx, e);
    }
    reader r = {in.p, in.p + in.size};
    JSValue v = decode(&r);
    if (in.room > 1 << 16) {
        free(in.p);
        in = (buffer){0};
    }
    if (status && !JS_IsException(v))
        return JS_Throw(ctx, v);
    return v;
}

static JSValue randomNumber(JSContext *c, JSValueConst self, int argc, JSValueConst *argv) {
    randomState ^= randomState >> 12;
    randomState ^= randomState << 25;
    randomState ^= randomState >> 27;
    return JS_NewFloat64(ctx, (double)((randomState * 0x2545F4914F6CDD1DULL) >> 11) / 9007199254740992.0);
}

static JSModuleDef *load(JSContext *c, const char *name, void *opaque, JSValueConst attributes) {
    JSValue args[2] = {JS_NewInt32(ctx, 0), JS_NewString(ctx, name)};
    JSValue text = native(ctx, JS_UNDEFINED, 2, (JSValueConst *)args);
    JS_FreeValue(ctx, args[1]);
    if (JS_IsException(text))
        return NULL;
    size_t n;
    const char *s = JS_ToCStringLen(ctx, &n, text);
    JS_FreeValue(ctx, text);
    if (!s)
        return NULL;
    JSValue m = JS_Eval(ctx, s, n, name, JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY);
    JS_FreeCString(ctx, s);
    if (JS_IsException(m))
        return NULL;
    JSModuleDef *d = JS_VALUE_GET_PTR(m);
    JS_FreeValue(ctx, m);
    return d;
}

// normalize has the server look up a module, whose full name also tells its version.
static char *normalize(JSContext *c, const char *base, const char *name, void *opaque) {
    JSValue args[2] = {JS_NewInt32(ctx, 9), JS_NewString(ctx, name)};
    JSValue full = native(ctx, JS_UNDEFINED, 2, (JSValueConst *)args);
    JS_FreeValue(ctx, args[1]);
    if (JS_IsException(full))
        return NULL;
    const char *s = JS_ToCString(ctx, full);
    JS_FreeValue(ctx, full);
    char *copy = s ? js_strdup(ctx, s) : NULL;
    JS_FreeCString(ctx, s);
    return copy;
}

// exchange returns where the server writes n bytes before a call, or the reply
// to one. It returns 0 if there is no memory.
EXPORT(exchange) uint8_t *exchange(uint32_t n) {
    in.size = in.failed = 0;
    if (!reserve(&in, n + 1))
        return NULL;
    in.size = n;
    in.p[n] = 0;
    return in.p;
}

EXPORT(result) uint8_t *result(void) { return out.p; }
EXPORT(resultSize) uint32_t resultSize(void) { return out.size; }

static int failStart(void) {
    JSValue e = JS_GetException(ctx);
    putString(&out, tString, e);
    JS_FreeValue(ctx, e);
    return sThrown;
}

// start prepares the context with the script in the exchange buffer, which is
// a function that gets the means to call the server, and returns the functions
// that describe exceptions and convert objects.
EXPORT(start) int start(uint32_t stack) {
    rt = JS_NewRuntime();
    if (!rt || !(ctx = JS_NewContext(rt)))
        return sBroken;
    JS_SetMaxStackSize(rt, stack);
    JS_SetInterruptHandler(rt, onInterrupt, NULL);
    JS_SetModuleLoaderFunc2(rt, normalize, load, NULL, NULL);
    JSValue global = JS_GetGlobalObject(ctx);
    JSValue math = JS_GetPropertyStr(ctx, global, "Math");
    JS_DefinePropertyValueStr(ctx, math, "random", JS_NewCFunction(ctx, randomNumber, "random", 0), JS_PROP_CONFIGURABLE | JS_PROP_WRITABLE);
    JS_FreeValue(ctx, math);
    for (int i = 0; i < constructors; i++)
        constructor[i] = JS_GetPropertyStr(ctx, global, constructorNames[i]);
    JSValue f = JS_Eval(ctx, (char *)in.p, in.size, "<server>", JS_EVAL_TYPE_GLOBAL);
    if (JS_IsException(f))
        return failStart();
    JSValue args[2] = {JS_NewCFunction(ctx, native, "server", 1), global};
    JSValue l = JS_Call(ctx, f, JS_UNDEFINED, 2, (JSValueConst *)args);
    JS_FreeValue(ctx, args[0]);
    JS_FreeValue(ctx, global);
    JS_FreeValue(ctx, f);
    if (JS_IsException(l))
        return failStart();
    describe = JS_GetPropertyUint32(ctx, l, 0);
    convert = JS_GetPropertyUint32(ctx, l, 1);
    toJSON = JS_GetPropertyUint32(ctx, l, 2);
    JS_FreeValue(ctx, l);
    JS_RunGC(rt);
    return sOK;
}

// wake is called in each copy of the prepared memory.
EXPORT(wake) void wake(uint64_t seed, uint32_t memory) {
    randomState = seed | 1;
    limit = memory;
    JS_SetMemoryLimit(rt, limit);
    JS_UpdateStackTop(rt);
}

// evaluate runs the script in the exchange buffer, whose first bytes are its
// name and a zero. With keep, the value, a function, is kept and its
// number is the result. Otherwise the script is only parsed.
EXPORT(evaluate) int evaluate(int module, int keep) {
    stopped = js_out_of_memory = 0;
    const char *name = (char *)in.p;
    size_t skip = strlen(name) + 1;
    size_t size = in.size - skip;
    char *text = malloc(size + 1 + skip);
    if (!text)
        return sBroken;
    memcpy(text, in.p + skip, size + 1);
    memcpy(text + size + 1, name, skip);
    JSValue f = JS_Eval(ctx, text, size, text + size + 1, (module ? JS_EVAL_TYPE_MODULE : JS_EVAL_TYPE_GLOBAL) | (keep ? 0 : JS_EVAL_FLAG_COMPILE_ONLY));
    free(text);
    if (JS_IsException(f))
        return fail();
    out.size = out.failed = 0;
    if (!keep) {
        JS_FreeValue(ctx, f);
        return sOK;
    }
    int i = 0;
    while (i < functionCount && !JS_IsUndefined(functions[i]))
        i++;
    if (i == functionRoom) {
        int room = functionRoom ? functionRoom * 2 : 16;
        JSValue *p = realloc(functions, room * sizeof *p);
        if (!p) {
            JS_FreeValue(ctx, f);
            return sBroken;
        }
        functions = p;
        functionRoom = room;
    }
    if (i == functionCount)
        functionCount++;
    functions[i] = f;
    put8(&out, tInt);
    put32(&out, i);
    return sOK;
}

EXPORT(forget) void forget(int i) {
    JS_FreeValue(ctx, functions[i]);
    functions[i] = JS_UNDEFINED;
}

// run executes what waits for promises.
static int run(void) {
    JSContext *c;
    int n;
    while ((n = JS_ExecutePendingJob(rt, &c)) > 0)
        ;
    return n;
}

// invoke calls a function with the list in the exchange buffer. how tells how
// to write the result, or with several results each of them.
EXPORT(invoke) int invoke(int f, int async, int results) {
    stopped = js_out_of_memory = 0;
    uint8_t how[results + 1];
    reader r = {in.p, in.p + in.size};
    for (int i = 0; i <= results; i++)
        how[i] = *r.p++;
    r.p++;
    uint32_t n = get32(&r);
    JSValue args[n + 1];
    uint32_t got = 0;
    for (; got < n; got++)
        if (JS_IsException(args[got] = decode(&r)))
            break;
    JSValue v = got < n ? JS_EXCEPTION : JS_Call(ctx, functions[f], JS_UNDEFINED, n, (JSValueConst *)args);
    while (got > 0)
        JS_FreeValue(ctx, args[--got]);
    if (JS_IsJobPending(rt)) {
        JSValue e = JS_IsException(v) ? JS_GetException(ctx) : JS_UNDEFINED;
        if (run() < 0) { // the job has failed, which nobody waits for
            JS_FreeValue(ctx, JS_GetException(ctx));
            if (stopped) {
                JS_FreeValue(ctx, e);
                JS_FreeValue(ctx, v);
                return sInterrupted;
            }
        }
        if (JS_IsException(v))
            JS_Throw(ctx, e);
    }
    if (async && !JS_IsException(v)) {
        JSValue p = v;
        switch (JS_PromiseState(ctx, p)) {
        case JS_PROMISE_FULFILLED:
            v = JS_PromiseResult(ctx, p);
            break;
        case JS_PROMISE_REJECTED:
            v = JS_Throw(ctx, JS_PromiseResult(ctx, p));
            break;
        case JS_PROMISE_PENDING:
            v = JS_ThrowTypeError(ctx, "the promise that the routine waits for is never settled");
            break;
        default:
            p = JS_UNDEFINED;
        }
        JS_FreeValue(ctx, p);
    }
    if (JS_IsException(v))
        return fail();
    if (out.room > 1 << 16) {
        free(out.p);
        out = (buffer){0};
    }
    out.size = out.failed = 0;
    if (results == 0) {
        encode(&out, v, how[0], 0);
    } else {
        put8(&out, tList);
        put32(&out, results + 1);
        for (int i = 0; i <= results && !out.failed; i++) {
            JSValue e = JS_GetPropertyUint32(ctx, v, i);
            encode(&out, e, how[i], 0);
            JS_FreeValue(ctx, e);
        }
    }
    JS_FreeValue(ctx, v);
    if (out.failed) {
        if (out.failed == 1)
            JS_ThrowOutOfMemory(ctx);
        return fail();
    }
    return sOK;
}

// used returns the bytes that objects take, and the number of objects.
EXPORT(used) uint64_t used(void) {
    JSMemoryUsage u;
    JS_ComputeMemoryUsage(rt, &u);
    return (uint64_t)u.malloc_size << 24 | (u.obj_count & 0xffffff);
}

EXPORT(collect) void collect(void) { JS_RunGC(rt); }
