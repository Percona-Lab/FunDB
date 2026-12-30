package store

import (
	"fmt"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"
)

// This file understands what MATCH ... AGAINST looks for. The rules are those of
// InnoDB, found out by comparing results with those of MySQL 9.7.

// TextQuery is a parsed search string.
type TextQuery struct {
	terms []textTerm
	root  textNode
	index *Index
	coll  Collation
}

// textTerm is a word whose list of rows a search needs.
type textTerm struct {
	weight []byte
	prefix bool // any word that begins like this
	places bool // for a phrase
}

// textNode is a part of a query. Without words, phrase and parts it is a word that no
// index has, so nothing fulfils it.
type textNode struct {
	op     byte // + - > < ~ or 0
	term   int  // -1: none
	phrase *textPhrase
	isList bool
	list   []*textNode
}

// textPhrase is a "phrase", or words that are near to each other.
type textPhrase struct {
	terms []int
	at    []int // their places in the phrase
	// text has all words, if there are some that the index does not have, so that
	// only the text itself can tell.
	text   []string
	within int // of how many words, 0: a phrase
}

// TextSyntaxError is a mistake in a search in boolean mode.
type TextSyntaxError string

func (e TextSyntaxError) Error() string { return "syntax error, " + string(e) }

type textParser struct {
	q     *TextQuery
	known map[string]int
	in    string
	token string // the next one; empty at the end
	kind  byte   // of it: 'w'ord, 'n'umber, 'p'hrase, or itself
	depth int
}

// ParseText parses a search string for a FULLTEXT index.
func (t *Table) ParseText(ix *Index, in string, boolean bool) (*TextQuery, error) {
	coll := t.textCollation(ix)
	if coll == CaseSensitive {
		in = strings.ToLower(in)
	}
	p := &textParser{q: &TextQuery{index: ix, coll: coll}, known: map[string]int{}, in: in}
	p.q.root.isList = true
	p.next()
	if boolean {
		list, err := p.list()
		p.q.root.list = list
		return p.q, err
	}
	for ; p.kind != 0; p.next() {
		if p.kind == 'p' && ix.Text.Ngram {
			p.kind = 'w' // any part of a phrase will do
		}
		switch p.kind {
		case 'p':
			p.q.root.list = append(p.q.root.list, p.phrase(0, p.token, 0))
		case 'w', 'n':
			ix.Text.words(p.token, p.q.coll, func(w string, indexed bool) {
				if indexed {
					p.q.root.list = append(p.q.root.list, p.word(0, w, false))
				}
			})
		}
	}
	return p.q, nil
}

// next reads the next token.
func (p *textParser) next() {
	for {
		p.in = strings.TrimLeft(p.in, " \t\r\n%")
		p.token, p.kind = "", 0
		if p.in == "" {
			return
		}
		if c := p.in[0]; c == '"' {
			end := strings.IndexAny(p.in[1:], "\"\n")
			if end < 0 || p.in[1+end] != '"' {
				p.in = p.in[1:]
				continue
			}
			p.token, p.kind, p.in = p.in[1:1+end], 'p', p.in[end+2:]
			return
		} else if strings.IndexByte("()+-<>~@*", c) >= 0 {
			p.token, p.kind, p.in = p.in[:1], c, p.in[1:]
			return
		}
		end := strings.IndexAny(p.in, "\" \t\r\n%()+-<>~@*")
		if end < 0 {
			end = len(p.in)
		}
		p.token, p.kind, p.in = p.in[:end], 'w', p.in[end:]
		if strings.Trim(p.token, "0123456789") == "" {
			p.kind = 'n'
		}
		return
	}
}

func (p *textParser) unexpected(expecting string) error {
	what := "'" + p.token + "'"
	switch p.kind {
	case 0:
		what = "$end"
	case 'w':
		what = "FTS_TERM"
	case 'n':
		what = "FTS_NUMB"
	case 'p':
		what = "FTS_TEXT"
	}
	if expecting != "" {
		expecting = ", expecting " + expecting
	}
	return TextSyntaxError("unexpected " + what + expecting)
}

// maxTextDepth limits brackets in brackets.
const maxTextDepth = 100

// list parses until the end or a closing bracket.
func (p *textParser) list() (out []*textNode, err error) {
	for {
		op := byte(0)
		switch p.kind {
		case 0:
			if p.depth > 0 {
				return nil, p.unexpected("")
			}
			return out, nil
		case ')':
			if p.depth == 0 {
				return nil, p.unexpected("$end")
			}
			return out, nil
		case '@':
			return nil, p.unexpected("$end")
		case '+', '-', '<', '>', '~':
			op = p.kind
			if p.next(); p.kind == 0 || strings.IndexByte(")@+-<>~", p.kind) >= 0 {
				return nil, p.unexpected("")
			}
		}
		if p.kind == '(' {
			if p.depth++; p.depth > maxTextDepth {
				return nil, TextSyntaxError("too many brackets")
			}
			p.next()
			list, err := p.list()
			if err != nil {
				return nil, err
			}
			p.depth--
			p.next()
			if len(list) > 0 {
				out = append(out, &textNode{op: op, term: -1, isList: true, list: list})
			}
			continue
		}
		if p.kind == 'p' {
			text, within := p.token, 0
			if p.next(); p.kind == '@' {
				if p.next(); p.kind != 'n' {
					return nil, p.unexpected("FTS_NUMB")
				}
				if within, err = strconv.Atoi(p.token); err != nil {
					within = 1 << 30
				}
				p.next()
			}
			out = append(out, p.phrase(op, text, within))
			continue
		}
		for p.kind != 'w' && p.kind != 'n' { // stars before a word mean nothing
			if p.kind != '*' {
				return nil, p.unexpected("FTS_TERM or FTS_NUMB or '*'")
			}
			p.next()
		}
		word := p.token
		p.next()
		wild := p.kind == '*'
		if wild {
			p.next()
		}
		out = append(out, p.words(op, word, wild)...)
	}
}

// words returns the nodes for what is between two separators, which can be several
// words, such as in "red,green".
func (p *textParser) words(op byte, s string, wild bool) (out []*textNode) {
	var parts []string
	runs(s, func(r string) {
		if n := utf8.RuneCountInString(r); len(parts) == 0 || p.q.index.Text.Ngram || n >= MinWord && n <= MaxWord {
			parts = append(parts, r)
		}
	})
	for i, w := range parts {
		wild := wild && i == len(parts)-1
		switch {
		case !p.q.index.Text.Ngram || wild && utf8.RuneCountInString(w) <= NgramSize:
			out = append(out, p.word(op, w, wild))
		default:
			out = append(out, p.phrase(op, w, 0))
		}
	}
	return out
}

func (p *textParser) word(op byte, w string, prefix bool) *textNode {
	n := &textNode{op: op, term: -1}
	if prefix || p.q.index.Text.indexes(w, p.q.coll) {
		n.term = p.term(w, prefix)
	}
	return n
}

func (p *textParser) term(w string, prefix bool) int {
	weight := AppendWeight(nil, w, p.q.coll)
	id := fmt.Sprint(prefix, string(weight))
	if i, known := p.known[id]; known {
		return i
	}
	p.known[id] = len(p.q.terms)
	p.q.terms = append(p.q.terms, textTerm{weight: weight, prefix: prefix})
	return len(p.q.terms) - 1
}

func (p *textParser) phrase(op byte, s string, within int) *textNode {
	if p.q.index.Text.Ngram {
		within = 0 // means nothing here
	}
	ph := &textPhrase{within: within}
	at, gaps := 0, false
	p.q.index.Text.words(s, p.q.coll, func(w string, indexed bool) {
		if !indexed && len(ph.terms) == 0 { // does not matter at the beginning
			return
		}
		at++
		ph.text = append(ph.text, w)
		if gaps = gaps || !indexed; !indexed {
			return
		}
		i := p.term(w, false)
		if within > 0 && slices.Contains(ph.terms, i) {
			return
		}
		ph.terms, ph.at = append(ph.terms, i), append(ph.at, at)
	})
	if !gaps || within > 0 {
		ph.text = nil
	}
	switch {
	case len(ph.terms) == 0:
		return &textNode{op: op, term: -1}
	case len(ph.terms) == 1 && ph.text == nil:
		return &textNode{op: op, term: ph.terms[0]}
	}
	for _, i := range ph.terms {
		p.q.terms[i].places = true
	}
	return &textNode{op: op, term: -1, phrase: ph}
}
