package main

import (
	"bytes"
	"fmt"
	"math"
	"reflect"
	"unsafe"

	"github.com/pingcap/tidb/pkg/parser"
	"github.com/pingcap/tidb/pkg/parser/ast"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"
	"github.com/pingcap/tidb/pkg/parser/types"
)

// The embedded structs with positions and texts, and fields that the parser never sets.
var left = map[string]bool{
	"node": true, "stmtNode": true, "ddlNode": true, "dmlNode": true, "exprNode": true, "TexprNode": true, "funcNode": true, "_": true,
	"BinaryArgs": true, "PrepStmt": true, "Re": true, "Sexpr": true, "PatChars": true, "PatTypes": true,
}

func setMore(p *parser.Parser) {
	c := parser.ParserConfig{EnableWindowFunction: !*nowin, EnableStrictDoubleTypeCheck: !*lax, EnableUnsupportedMySQLSyntax: *more}
	p.SetParserConfig(c)
	p.SetMariaDB(*maria)
}

func reflectOf(n ast.Node) reflect.Value { return reflect.ValueOf(n) }

// dumper writes values as Type{Field:value,...}. Fields with the zero value are left out.
type dumper struct{ w *bytes.Buffer }

// open gives access to a field that is not exported.
func open(v reflect.Value) reflect.Value {
	if v.CanInterface() || !v.CanAddr() {
		return v
	}
	return reflect.NewAt(v.Type(), unsafe.Pointer(v.UnsafeAddr())).Elem()
}

func (d dumper) value(v reflect.Value) {
	w := d.w
	switch v.Kind() {
	case reflect.Interface:
		if v.IsNil() {
			w.WriteString("nil")
			return
		}
		d.value(v.Elem())
	case reflect.Pointer:
		if v.IsNil() {
			w.WriteString("nil")
			return
		}
		if v.Elem().Kind() != reflect.Struct && v.Elem().Kind() != reflect.Interface {
			w.WriteByte('&')
		}
		d.value(v.Elem())
	case reflect.Bool:
		fmt.Fprintf(w, "%t", v.Bool())
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		fmt.Fprintf(w, "%d", v.Int())
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		fmt.Fprintf(w, "%d", v.Uint())
	case reflect.Float64:
		fmt.Fprintf(w, "%016xf", math.Float64bits(v.Float()))
	case reflect.String:
		w.WriteString(quote(v.String()))
	case reflect.Slice, reflect.Array:
		w.WriteByte('[')
		for i := 0; i < v.Len(); i++ {
			if i > 0 {
				w.WriteByte(',')
			}
			d.value(open(v.Index(i)))
		}
		w.WriteByte(']')
	case reflect.Struct:
		if !v.CanAddr() {
			p := reflect.New(v.Type())
			p.Elem().Set(v)
			v = p.Elem()
		}
		d.fields(v)
	default:
		fmt.Fprintf(w, "?%s", v.Type())
	}
}

func (d dumper) fields(v reflect.Value) {
	w := d.w
	switch x := v.Addr().Interface().(type) {
	case *ast.CIStr:
		w.WriteString(quote(x.O))
		return
	case *types.FieldType:
		fmt.Fprintf(w, "Type{%d/%d,%x,%d,%d,%s,%s", x.GetType(), x.GetGeometryType(), x.GetFlag(), x.GetFlen(), x.GetDecimal(), quote(x.GetCharset()), quote(x.GetCollate()))
		for i, e := range x.GetElems() {
			fmt.Fprintf(w, ",%s", quote(e))
			if x.GetElemIsBinaryLit(i) {
				w.WriteByte('b')
			}
		}
		if x.IsArray() {
			w.WriteString(",array")
		}
		w.WriteByte('}')
		return
	case *driver.ParamMarkerExpr:
		fmt.Fprintf(w, "ParamMarkerExpr{%d}@%d", x.Offset, x.OriginTextPosition())
		return
	case *driver.ValueExpr:
		w.WriteString("ValueExpr{")
		switch x.Kind() {
		case driver.KindNull:
			w.WriteString("NULL")
		case driver.KindInt64:
			fmt.Fprintf(w, "%d", x.GetInt64())
		case driver.KindUint64:
			fmt.Fprintf(w, "%du", x.GetUint64())
		case driver.KindFloat64:
			fmt.Fprintf(w, "%016xf", math.Float64bits(x.GetFloat64()))
		case driver.KindString:
			w.WriteString(quote(x.GetString()))
		case driver.KindMysqlDecimal:
			fmt.Fprintf(w, "%sm", x.GetMysqlDecimal().String())
		case driver.KindBinaryLiteral:
			fmt.Fprintf(w, "x%s", quote(string(x.GetBinaryLiteral())))
		default:
			fmt.Fprintf(w, "?%d", x.Kind())
		}
		w.WriteByte(',')
		d.fields(reflect.ValueOf(&x.Type).Elem())
		fmt.Fprintf(w, ",%d}@%d", x.GetProjectionOffset(), x.OriginTextPosition())
		return
	}
	w.WriteString(v.Type().Name())
	w.WriteByte('{')
	first := true
	for i := 0; i < v.NumField(); i++ {
		f := v.Type().Field(i)
		if left[f.Name] || f.Anonymous && left[f.Type.Name()] {
			continue
		}
		x := open(v.Field(i))
		if zero(x) {
			continue
		}
		if !first {
			w.WriteByte(',')
		}
		first = false
		w.WriteString(f.Name)
		w.WriteByte(':')
		d.value(x)
		// Rules without a value change the position of the last default value: a place of the
		// parser's stack still has it. That is an accident, so it is not compared.
		if v.Type().Name() == "ColumnOption" && f.Name == "Expr" {
			if t := bytes.TrimRight(w.Bytes(), "0123456789"); t[len(t)-1] == '@' {
				w.Truncate(len(t) - 1)
			}
		}
	}
	w.WriteByte('}')
	switch x := v.Addr().Interface().(type) {
	case ast.ExprNode:
		if e, ok := x.(*ast.ExistsSubqueryExpr); ok && e.Not {
			return // changed by later rules, as the one of default values
		}
		fmt.Fprintf(w, "@%d", x.OriginTextPosition())
	case ast.StmtNode:
		d.text(x)
	case *ast.SelectField:
		d.text(x)
	}
}

func (d dumper) text(n ast.Node) {
	if n.OriginalText() == "" {
		return
	}
	fmt.Fprintf(d.w, "=%s", quote(n.OriginalText()))
	if n.Text() != n.OriginalText() {
		fmt.Fprintf(d.w, "~%s", quote(n.Text()))
	}
}

// zero tells whether nothing is set in a field. Empty lists and missing ones are the same.
func zero(v reflect.Value) bool {
	switch v.Kind() {
	case reflect.Slice, reflect.Array:
		return v.Len() == 0
	case reflect.Struct:
		for i := 0; i < v.NumField(); i++ {
			f := v.Type().Field(i)
			if f.Name == "node" || f.Name == "stmtNode" || left[f.Name] {
				continue
			}
			if !zero(v.Field(i)) {
				return false
			}
		}
		return true
	}
	return v.IsZero()
}
