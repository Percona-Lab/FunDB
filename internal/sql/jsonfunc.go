package sql

import (
	"errors"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Error numbers that the protocol library does not define.
const (
	erInvalidJSON         = 3140
	erInvalidJSONArgument = 3141
	erInvalidJSONPath     = 3143
	erInvalidJSONCharset  = 3144
	erWrongJSONType       = 3146
	erJSONPathWildcard    = 3149
	erJSONRootOnly        = 3153
	erJSONOneOrAll        = 3154
	erJSONNullKey         = 3158
	erJSONPathNotCell     = 3165
)

// jsonCall is one evaluation of a JSON function.
type jsonCall struct {
	name string
	args []*expr
	vals []store.Value
	env  *env
}

func (c *jsonCall) maria() bool {
	return c.env != nil && c.env.execution != nil && c.env.session != nil && c.env.session.maria()
}

// value is jsonValue for a result.
func (c *jsonCall) value(doc any) store.Value {
	if c.maria() {
		doc = asWritten(doc)
	}
	return jsonValue(doc)
}

func (c *jsonCall) pretty(doc any) string {
	if !c.maria() {
		return string(appendJSON(nil, doc, 0))
	}
	// With four spaces instead of two
	lines := strings.Split(string(appendJSON(nil, asWritten(doc), 0)), "\n")
	for i, l := range lines {
		text := strings.TrimLeft(l, " ")
		lines[i] = strings.Repeat(" ", 2*(len(l)-len(text))) + text
	}
	return strings.Join(lines, "\n")
}

// wrong turns an error about an argument into a warning, as MariaDB does.
func (c *jsonCall) wrong(err error) error {
	var my *mysql.MyError
	if !c.maria() || !errors.As(err, &my) || my.Code < 3140 || my.Code > 3158 {
		return err
	}
	code, message := uint16(4038), "Syntax error in JSON text in argument 1 to function '"+c.name+"' at position 1"
	if my.Code == erInvalidJSONPath || my.Code == erJSONPathWildcard {
		code, message = 4042, "Syntax error in JSON path in argument 2 to function '"+c.name+"' at position 1"
	}
	c.env.warn("Warning", code, message)
	return nil
}

// doc returns argument i as a document: text is parsed.
func (c *jsonCall) doc(i int) (any, error) {
	v := c.vals[i]
	switch v.K {
	case store.JSON:
		return jsonOf(v)
	case store.String, store.Enum, store.Set:
		x, e := parseJSON(v.S)
		if e != nil {
			if e.text == tooDeep {
				return nil, mysql.NewError(erJSONTooDeep, tooDeep)
			}
			return nil, mysql.NewError(erInvalidJSONArgument, "Invalid JSON text in argument "+strconv.Itoa(i+1)+" to function "+c.name+
				": \""+e.text+"\" at position "+strconv.Itoa(e.at)+".")
		}
		return x, nil
	case store.Bytes:
		return nil, mysql.NewError(erInvalidJSONCharset, "Cannot create a JSON value from a string with CHARACTER SET 'binary'.")
	}
	return nil, mysql.NewError(erWrongJSONType, "Invalid data type for JSON data in argument "+strconv.Itoa(i+1)+" to function "+c.name+
		"; a JSON string or JSON type is required.")
}

// val returns argument i as a value in a document: text is a string.
func (c *jsonCall) val(i int) (any, error) {
	v := c.vals[i]
	if v.IsNull() {
		return nil, nil
	}
	if c.args[i].truth && v.IsInteger() {
		return v.N != 0, nil
	}
	return c.env.session.jsonMember(c.args[i], v)
}

// path returns the path in argument i.
func (c *jsonCall) path(i int, wild bool) ([]jsonLeg, error) {
	legs, err := parseJSONPath(c.vals[i].String())
	if err == nil && !wild && wildPath(legs) {
		err = mysql.NewError(erJSONPathWildcard, "In this situation, path expressions may not contain the * and ** tokens or an array range.")
	}
	return legs, err
}

// jsonFunction returns a function whose result is NULL if one of its first
// strict arguments is.
func jsonFunction(name string, low, high, strict int, t typ, f func(c *jsonCall) (store.Value, error)) function {
	return function{low, high, func(args []*expr) *expr {
		return applyIn(t, false, args, func(e *env, a []store.Value) (store.Value, error) {
			for i, v := range a {
				if i < strict && v.IsNull() {
					return v, nil
				}
			}
			c := &jsonCall{name, args, a, e}
			v, err := f(c)
			if err != nil {
				return store.Value{}, c.wrong(err)
			}
			return v, nil
		})
	}}
}

var jsonType = typ{kind: store.JSON}

// jsonModify is for functions that change documents at paths.
func jsonModify(name string, at int, apply func(c *jsonCall, doc any, legs []jsonLeg, val any) (any, error)) function {
	return jsonFunction(name, 3, many, 1, jsonType, func(c *jsonCall) (store.Value, error) {
		if len(c.vals)%2 == 0 {
			return store.Value{}, mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, name)
		}
		doc, err := c.doc(0)
		if err != nil {
			return store.Value{}, err
		}
		for i := 1; i < len(c.vals); i += 2 {
			if c.vals[i].IsNull() {
				return store.Value{}, nil
			}
			legs, err := c.path(i, false)
			if err != nil {
				return store.Value{}, err
			}
			val, err := c.val(i + 1)
			if err != nil {
				return store.Value{}, err
			}
			if doc, err = apply(c, doc, legs, val); err != nil {
				return store.Value{}, err
			}
		}
		return c.value(doc), nil
	})
}

func jsonSetter(name string, existing, missing bool) function {
	return jsonModify(name, 1, func(_ *jsonCall, doc any, legs []jsonLeg, val any) (any, error) {
		return jsonChange(doc, legs, func(_ any, exists bool) (any, bool) {
			return val, exists && existing || !exists && missing
		}), nil
	})
}

func jsonMerger(name string, merge func(a, b any) any) function {
	return jsonFunction(name, 2, many, 0, jsonType, func(c *jsonCall) (store.Value, error) {
		var doc any
		null := false
		for i := range c.vals {
			if c.vals[i].IsNull() {
				null = true
				continue
			}
			d, err := c.doc(i)
			if err != nil {
				return store.Value{}, err
			}
			if i == 0 || null && name == "json_merge_patch" && jsonRank(d) != 3 {
				doc, null = d, false
			} else if !null {
				doc = merge(doc, d)
			}
		}
		if null {
			return store.Value{}, nil
		}
		return c.value(doc), nil
	})
}

func oneOrAll(name string, v store.Value) (all bool, err error) {
	switch strings.ToLower(v.String()) {
	case "one":
		return false, nil
	case "all":
		return true, nil
	}
	return false, mysql.NewError(erJSONOneOrAll, "The oneOrAll argument to "+name+" may take these values: 'one' or 'all'.")
}

// jsonAt returns the document in argument 0, or the part of it that the path in
// the last argument leads to if there are n arguments.
func (c *jsonCall) at(n int) (v any, found bool, err error) {
	doc, err := c.doc(0)
	if err != nil || len(c.vals) < n {
		return doc, true, err
	}
	legs, err := c.path(n-1, false)
	if err != nil {
		return nil, false, err
	}
	jsonFind(doc, legs, func(x any) { v, found = x, true })
	return v, found, nil
}

func jsonExtract(c *jsonCall) (store.Value, error) {
	doc, err := c.doc(0)
	if err != nil {
		return store.Value{}, err
	}
	var found []any
	single := len(c.vals) == 2
	for i := 1; i < len(c.vals); i++ {
		if c.vals[i].IsNull() {
			return store.Value{}, nil
		}
		legs, err := c.path(i, true)
		if err != nil {
			return store.Value{}, err
		}
		single = single && !wildPath(legs)
		jsonFind(doc, legs, func(v any) { found = append(found, v) })
	}
	switch {
	case len(found) == 0:
		return store.Value{}, nil
	case single:
		return c.value(found[0]), nil
	}
	return c.value(found), nil
}

func jsonSearch(c *jsonCall) (store.Value, error) {
	all, err := oneOrAll(c.name, c.vals[1])
	if err != nil {
		return store.Value{}, err
	}
	doc, err := c.doc(0)
	if err != nil {
		return store.Value{}, err
	}
	escape := '\\'
	if len(c.vals) > 3 && !c.vals[3].IsNull() && c.vals[3].String() != "" {
		r := []rune(c.vals[3].String())
		if len(r) > 1 {
			return store.Value{}, mysql.NewError(1210, "Incorrect arguments to ESCAPE")
		}
		escape = r[0]
	}
	match := store.LikePattern(c.vals[2].String(), escape, store.Binary)
	var found []any
	var walk func(v any, path string)
	walk = func(v any, path string) {
		if len(found) > 0 && !all {
			return
		}
		switch x := v.(type) {
		case string:
			if match(x) && !slices.Contains(found, any(path)) {
				found = append(found, path)
			}
		case []any:
			for i, e := range x {
				walk(e, path+"["+strconv.Itoa(i)+"]")
			}
		case jsonObject:
			for _, m := range x {
				walk(m.val, path+"."+jsonPathKey(m.key))
			}
		}
	}
	if len(c.vals) <= 4 {
		walk(doc, "$")
	}
	for i := 4; i < len(c.vals); i++ {
		if c.vals[i].IsNull() {
			return store.Value{}, nil
		}
		legs, err := c.path(i, true)
		if err != nil {
			return store.Value{}, err
		}
		wild := wildPath(legs)
		jsonPaths(doc, legs, "$", func(v any, at string) {
			if !wild {
				at = strings.TrimSpace(c.vals[i].String())
			}
			walk(v, at)
		})
	}
	switch {
	case len(found) == 0:
		return store.Value{}, nil
	case len(found) == 1:
		return c.value(found[0]), nil
	}
	return c.value(found), nil
}

func jsonPathKey(k string) string {
	for i, r := range k {
		if !(r == '_' || r == '$' || r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || i > 0 && r >= '0' && r <= '9' || r > 127) {
			return string(appendJSONText(nil, k))
		}
	}
	if k == "" {
		return `""`
	}
	return k
}

func init() {
	truthType := typ{kind: store.Int, truth: true}
	text := typ{kind: store.String, length: 1 << 16}
	yes := func(b bool, err error) (store.Value, error) { return boolean(b), err }
	number := typ{kind: store.Int}
	for name, f := range map[string]function{
		"json_valid": jsonFunction("json_valid", 1, 1, 1, truthType, func(c *jsonCall) (store.Value, error) {
			_, err := c.doc(0)
			return boolean(err == nil), nil
		}),
		"json_type": jsonFunction("json_type", 1, 1, 1, text, func(c *jsonCall) (store.Value, error) {
			doc, err := c.doc(0)
			if tag := c.vals[0].N; c.vals[0].K == store.JSON && tag > 0 && tag < uint64(len(jsonTags)) {
				return store.StringValue(jsonTags[tag]), err
			}
			return store.StringValue(jsonTypeName(doc)), err
		}),
		"json_extract": jsonFunction("json_extract", 2, many, 1, jsonType, jsonExtract),
		"json_unquote": jsonFunction("json_unquote", 1, 1, 1, text, unquoteJSON),
		"json_quote": jsonFunction("json_quote", 1, 1, 1, text, func(c *jsonCall) (store.Value, error) {
			if !c.vals[0].IsText() {
				return store.Value{}, wrongJSONText(c.name)
			}
			return store.StringValue(string(appendJSONText(nil, c.vals[0].String()))), nil
		}),
		"json_array": jsonFunction("json_array", 0, many, 0, jsonType, func(c *jsonCall) (store.Value, error) {
			a := make([]any, len(c.vals))
			for i := range a {
				var err error
				if a[i], err = c.val(i); err != nil {
					return store.Value{}, err
				}
			}
			return c.value(a), nil
		}),
		"json_object": jsonFunction("json_object", 0, many, 0, jsonType, func(c *jsonCall) (store.Value, error) {
			if len(c.vals)%2 != 0 {
				return store.Value{}, mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, "JSON_OBJECT")
			}
			o := jsonObject{}
			for i := 0; i < len(c.vals); i += 2 {
				if c.vals[i].IsNull() {
					return store.Value{}, mysql.NewError(erJSONNullKey, "JSON documents may not contain NULL member names.")
				}
				v, err := c.val(i + 1)
				if err != nil {
					return store.Value{}, err
				}
				o = append(o, jsonMember{key: c.vals[i].String(), val: v})
			}
			return c.value(normalObject(o)), nil
		}),
		"json_set": jsonSetter("json_set", true, true), "json_insert": jsonSetter("json_insert", false, true),
		"json_replace": jsonSetter("json_replace", true, false),
		"json_array_append": jsonModify("json_array_append", 1, func(_ *jsonCall, doc any, legs []jsonLeg, val any) (any, error) {
			return jsonChange(doc, legs, func(old any, exists bool) (any, bool) {
				if a, isArray := old.([]any); isArray {
					return append(slices.Clone(a), val), exists
				}
				return []any{old, val}, exists
			}), nil
		}),
		"json_array_insert": jsonModify("json_array_insert", 1, func(_ *jsonCall, doc any, legs []jsonLeg, val any) (any, error) {
			if len(legs) == 0 || legs[len(legs)-1].kind != '[' {
				return nil, mysql.NewError(erJSONPathNotCell, "A path expression is not a path to a cell in an array.")
			}
			last := legs[len(legs)-1]
			return jsonChange(doc, legs[:len(legs)-1], func(old any, exists bool) (any, bool) {
				a, isArray := old.([]any)
				if !isArray || !exists {
					return nil, false
				}
				return slices.Insert(slices.Clone(a), min(max(jsonIndex(last.from, len(a)), 0), len(a)), val), true
			}), nil
		}),
		"json_remove": jsonFunction("json_remove", 2, many, many, jsonType, func(c *jsonCall) (store.Value, error) {
			doc, err := c.doc(0)
			if err != nil {
				return store.Value{}, err
			}
			for i := 1; i < len(c.vals); i++ {
				legs, err := c.path(i, false)
				if err != nil {
					return store.Value{}, err
				}
				if len(legs) == 0 {
					return store.Value{}, mysql.NewError(erJSONRootOnly, "The path expression '$' is not allowed in this context.")
				}
				doc = jsonRemove(doc, legs)
			}
			return c.value(doc), nil
		}),
		"json_merge_preserve": jsonMerger("json_merge_preserve", jsonMerge),
		"json_merge_patch":    jsonMerger("json_merge_patch", jsonPatch),
		"json_contains": jsonFunction("json_contains", 2, 3, 3, truthType, func(c *jsonCall) (store.Value, error) {
			part, found, err := c.at(3)
			if err != nil || !found {
				return store.Value{}, err
			}
			want, err := c.doc(1)
			return yes(err == nil && jsonContains(part, want), err)
		}),
		"json_overlaps": jsonFunction("json_overlaps", 2, 2, 2, truthType, func(c *jsonCall) (store.Value, error) {
			a, err := c.doc(0)
			if err != nil {
				return store.Value{}, err
			}
			b, err := c.doc(1)
			return yes(err == nil && jsonOverlaps(a, b), err)
		}),
		"json_memberof": jsonFunction("member of", 2, 2, 2, truthType, func(c *jsonCall) (store.Value, error) {
			v, err := c.val(0)
			if err != nil {
				return store.Value{}, err
			}
			list, err := c.doc(1)
			a, isArray := list.([]any)
			if !isArray {
				a = []any{list}
			}
			return yes(slices.ContainsFunc(a, func(e any) bool { return compareJSON(e, v) == 0 }), err)
		}),
		"json_contains_path": jsonFunction("json_contains_path", 3, many, 2, truthType, func(c *jsonCall) (store.Value, error) {
			doc, err := c.doc(0)
			if err != nil {
				return store.Value{}, err
			}
			all, err := oneOrAll("json_contains_path", c.vals[1])
			if err != nil {
				return store.Value{}, err
			}
			for i := 2; i < len(c.vals); i++ {
				if c.vals[i].IsNull() {
					return store.Value{}, nil
				}
				legs, err := c.path(i, true)
				if err != nil {
					return store.Value{}, err
				}
				found := false
				jsonFind(doc, legs, func(any) { found = true })
				if found != all {
					return boolean(found), nil
				}
			}
			return boolean(all), nil
		}),
		"json_keys": jsonFunction("json_keys", 1, 2, 2, jsonType, func(c *jsonCall) (store.Value, error) {
			part, _, err := c.at(2)
			o, isObject := part.(jsonObject)
			if err != nil || !isObject {
				return store.Value{}, err
			}
			keys := make([]any, len(o))
			for i, m := range o {
				keys[i] = m.key
			}
			return c.value(keys), nil
		}),
		"json_length": jsonFunction("json_length", 1, 2, 2, number, func(c *jsonCall) (store.Value, error) {
			doc, err := c.doc(0)
			if err != nil {
				return store.Value{}, err
			}
			part := doc
			if len(c.vals) == 2 {
				legs, err := c.path(1, true)
				if err != nil {
					return store.Value{}, err
				}
				var found []any
				jsonFind(doc, legs, func(v any) { found = append(found, v) })
				if len(found) == 0 {
					return store.Value{}, nil
				}
				if part = found[0]; wildPath(legs) {
					part = found
				}
			}
			switch x := part.(type) {
			case []any:
				return store.IntValue(int64(len(x))), nil
			case jsonObject:
				return store.IntValue(int64(len(x))), nil
			}
			return store.IntValue(1), nil
		}),
		"json_depth": jsonFunction("json_depth", 1, 1, 1, number, func(c *jsonCall) (store.Value, error) {
			doc, err := c.doc(0)
			return store.IntValue(int64(jsonDepth(doc))), err
		}),
		"json_pretty": jsonFunction("json_pretty", 1, 1, 1, text, func(c *jsonCall) (store.Value, error) {
			doc, err := c.doc(0)
			if err != nil {
				return store.Value{}, err
			}
			return store.StringValue(c.pretty(doc)), nil
		}),
		"json_storage_size": jsonFunction("json_storage_size", 1, 1, 1, number, func(c *jsonCall) (store.Value, error) {
			doc, err := c.doc(0)
			if err != nil {
				return store.Value{}, err
			}
			return store.IntValue(int64(store.JSONSize(jsonValue(doc).S))), nil
		}),
		"json_storage_free": jsonFunction("json_storage_free", 1, 1, 1, number, func(c *jsonCall) (store.Value, error) {
			_, err := c.doc(0)
			return store.IntValue(0), err
		}),
		"json_search": jsonFunction("json_search", 3, many, 3, jsonType, jsonSearch),
	} {
		functions[name] = f
	}
	merge := functions["json_merge_preserve"]
	functions["json_merge"] = function{2, many, func(args []*expr) *expr {
		e := merge.compile(args)
		join := e.eval
		e.eval = func(x *env) (store.Value, error) {
			if x != nil && x.execution != nil && x.session != nil && x.first(e) {
				x.warn("Warning", mysql.ER_WARN_DEPRECATED_SYNTAX, "'JSON_MERGE' is deprecated and will be removed in a future release. Please use JSON_MERGE_PRESERVE/JSON_MERGE_PATCH instead")
			}
			return join(x)
		}
		return e
	}}
}

func wrongJSONText(function string) error {
	return mysql.NewError(3064, "Incorrect type for argument 1 in function "+function+".")
}

func unquoteJSON(c *jsonCall) (store.Value, error) {
	v := c.vals[0]
	if v.K == store.JSON {
		doc, err := c.doc(0)
		return store.StringValue(jsonUnquote(doc)), err
	}
	if !v.IsText() && v.K != store.Enum && v.K != store.Set {
		return store.Value{}, wrongJSONText(c.name)
	}
	s := v.String()
	if len(s) < 2 || s[0] != '"' || s[len(s)-1] != '"' {
		return store.StringValue(s), nil
	}
	x, err := c.doc(0)
	if err != nil {
		return store.Value{}, err
	}
	return store.StringValue(jsonUnquote(x)), nil
}
