package store

import (
	"bytes"
	"encoding/binary"
	"slices"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A FULLTEXT index has one entry for each different word of a row:
//
//	(ks, "i", tableID, indexID, word, pk...) -> how often it occurs, and where
//
// The word is stored as its collation weights, so that equal words share a range,
// which is sorted by primary key. A transaction writes the entries together with
// the row, so a search sees exactly the rows that the transaction sees. Nothing is
// shared among rows, such as the number of rows with a word: a search counts them,
// and so writers of different rows never conflict.

// TextIndex is what makes an index a FULLTEXT index. The rules for words are
// InnoDB's with its default settings.
type TextIndex struct {
	// Ngram divides text into all sequences of two characters, for languages
	// without spaces between words.
	Ngram bool `json:"ngram,omitempty"`
	// AllWords indexes stopwords too.
	AllWords bool `json:"all_words,omitempty"`
}

const (
	// MinWord and MaxWord are the shortest and the longest word in an index, and
	// NgramSize the size of ngrams, all in characters.
	MinWord   = 3
	MaxWord   = 84
	NgramSize = 2

	// maxPlaces limits the bytes that tell where in a row a word occurs, as they have
	// to fit into one value. Phrases are not found among later occurrences.
	maxPlaces = 80000
)

// Stopwords are InnoDB's.
var Stopwords = strings.Fields("a about an are as at be by com de en for from how i in is it la of on or that the this to was what when where who will with und the www")

// stopwords has them as weights, by collation.
var stopwords [collationCount]map[string]bool

func init() {
	for c := range stopwords {
		stopwords[c] = map[string]bool{}
		for _, w := range Stopwords {
			stopwords[c][string(AppendWeight(nil, w, Collation(c)))] = true
		}
	}
}

func (x *TextIndex) stop(word string, c Collation) bool {
	return !x.AllWords && stopwords[c][string(AppendWeight(nil, word, c))]
}

func isWordRune(r rune) bool {
	if r < utf8.RuneSelf {
		return r == '_' || r >= '0' && r <= '9' || r|0x20 >= 'a' && r|0x20 <= 'z'
	}
	return r != utf8.RuneError && (unicode.IsLetter(r) || unicode.IsNumber(r) || unicode.IsMark(r))
}

// runs calls fn for every run of letters and digits in s.
func runs(s string, fn func(string)) {
	from := -1
	for i, r := range s {
		if isWordRune(r) {
			if from < 0 {
				from = i
			}
		} else if from >= 0 {
			fn(s[from:i])
			from = -1
		}
	}
	if from >= 0 {
		fn(s[from:])
	}
}

// ngrams calls fn for every sequence of NgramSize characters in a run.
func ngrams(run string, fn func(string)) {
	var starts [NgramSize]int
	n := 0
	for i := range run {
		if n >= NgramSize {
			fn(run[starts[n%NgramSize]:i])
		}
		starts[n%NgramSize] = i
		n++
	}
	if n >= NgramSize {
		fn(run[starts[n%NgramSize]:])
	}
}

// words calls fn for every word in s, in order. indexed tells whether the index
// has it; others only take up a place.
func (x *TextIndex) words(s string, c Collation, fn func(word string, indexed bool)) {
	if c == CaseSensitive {
		s = strings.ToLower(s) // searches ignore case with this one as well, but not accents
	}
	runs(s, func(run string) {
		if !x.Ngram {
			fn(run, x.indexes(run, c))
			return
		}
		ngrams(run, func(g string) { fn(g, x.indexes(g, c)) })
	})
}

func (x *TextIndex) indexes(word string, c Collation) bool {
	if x.Ngram {
		// A stopword in an ngram rules it out, which concerns those of one letter, but
		// not the same with an accent.
		return !x.AllWords && !x.stop(word, c) && !strings.ContainsAny(word, "aiAI") || x.AllWords
	}
	if len(word) < MinWord {
		return false
	}
	n := len(word)
	if n > MaxWord || !isASCII(word) {
		n = utf8.RuneCountInString(word)
	}
	return n >= MinWord && n <= MaxWord && !x.stop(word, c)
}

// occurrences is where in a row a word is.
type occurrences struct {
	n      int
	last   int
	places []byte // the distance of each from the one before
}

func (o *occurrences) add(at int) {
	if o.n++; len(o.places) < maxPlaces {
		o.places = binary.AppendUvarint(o.places, uint64(at-o.last))
		o.last = at
	}
}

func (o *occurrences) encode() []byte {
	return append(binary.AppendUvarint(make([]byte, 0, len(o.places)+2), uint64(o.n)), o.places...)
}

// collation returns how a FULLTEXT index compares words.
func (t *Table) textCollation(ix *Index) Collation { return t.Columns[ix.Columns[0]].Collation }

// textEntries returns the entries of a row in a FULLTEXT index. The place of a word is its
// number in the row times the number of columns, plus that of its column. So words follow
// each other in the same column if their places differ by just the number of columns.
func (t *Table) textEntries(ix *Index, row Row) map[string][]byte {
	if row == nil {
		return nil
	}
	coll := t.textCollation(ix)
	found := map[string]*occurrences{}
	var weight []byte
	at := 0
	for n, c := range ix.Columns {
		if row[c].IsNull() {
			continue
		}
		ix.Text.words(row[c].S, coll, func(word string, indexed bool) {
			at++
			if !indexed {
				return
			}
			weight = AppendWeight(weight[:0], word, coll)
			o := found[string(weight)]
			if o == nil {
				o = &occurrences{}
				found[string(weight)] = o
			}
			o.add(at*len(ix.Columns) + n)
		})
	}
	pk := packValues(nil, row, t.PrimaryKey)
	out := make(map[string][]byte, len(found))
	for w, o := range found {
		out[string(ix.wordKey([]byte(w), pk))] = o.encode()
	}
	return out
}

func (ix *Index) wordKey(weight, rest []byte) []byte {
	return append(append(slices.Clip(ix.prefix), tuple.Tuple{weight}.Pack()...), rest...)
}

// built is false for a FULLTEXT index from before FunDB built them.
func (ix *Index) built() bool { return ix.Text != nil || ix.Vector != nil || ix.Spatial != nil }

// everyIndex returns the indexes of t, including those for text and vectors.
func (t *Table) everyIndex() []*Index {
	if len(t.FullText) == 0 {
		return t.Indexes
	}
	all := slices.Clone(t.Indexes)
	for _, ix := range t.FullText {
		if ix.built() {
			all = append(all, ix)
		}
	}
	return all
}

// entries calls fn for every entry of row in ix that a statement writes. The value of one that has none is nil.
func (t *Table) entries(ix *Index, row Row, fn func(k fdb.Key, v []byte)) {
	if ix.Text != nil {
		for k, v := range t.textEntries(ix, row) {
			fn(fdb.Key(k), v)
		}
		return
	}
	if ix.Vector != nil {
		if k, v := t.vectorEntry(ix, row); k != nil {
			fn(k, v)
		}
		return
	}
	if ix.Spatial != nil {
		k, v, level := t.spatialEntry(ix, row)
		if k != nil {
			fn(k, v)
		}
		if k != nil || level == noPlace {
			fn(ix.levelKey(level), []byte{})
		}
		return
	}
	k, v, _ := t.indexEntry(ix, row)
	fn(k, v)
}

// putText makes the entries of a FULLTEXT index for a row that was old those for
// row. Either can be nil.
func (b *Batch) putText(tab *Table, ix *Index, old, row Row) {
	if old != nil && row != nil && bytes.Equal(tab.RowKey(old), tab.RowKey(row)) &&
		!slices.ContainsFunc(ix.Columns, func(c int) bool { return old[c].K != row[c].K || old[c].S != row[c].S }) {
		return
	}
	before, now := tab.textEntries(ix, old), tab.textEntries(ix, row)
	for k := range before {
		if _, stays := now[k]; !stays {
			b.put(fdb.Key(k), nil)
		}
	}
	for k, v := range now {
		if was, there := before[k]; !there || !bytes.Equal(was, v) {
			b.put(fdb.Key(k), v)
		}
	}
}

func (b *Batch) putTexts(tab *Table, old, row Row) {
	for _, ix := range tab.FullText {
		if ix.Text != nil {
			b.putText(tab, ix, old, row)
		} else if ix.Vector != nil {
			b.putVector(tab, ix, old, row)
		} else if ix.Spatial != nil {
			b.putSpatial(tab, ix, old, row)
		}
	}
}
