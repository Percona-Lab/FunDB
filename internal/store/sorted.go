package store

import (
	"bytes"
	"slices"
	"sync/atomic"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// The entries of most indexes come in another order than the rows. Stored as they come, each
// of them would change another page of the storage servers, which costs many times as much as
// the entry. So a Load keeps them in memory, and stores many of them at once in their order.
// That is a run. The more memory there is, the fewer runs, and the closer together their
// entries are.

// LoadMemory is how many bytes all loads of the process together may keep in this way.
var LoadMemory atomic.Int64

// loads is how many of them there are.
var loads atomic.Int64

func init() { LoadMemory.Store(256 << 20) }

// A pile is keys and values in any order. It has no pointers to them, so that the garbage
// collector has little to do.
type pile struct {
	blocks [][]byte
	refs   []pileRef
	size   int64
}

type pileRef struct {
	block, at  uint32
	key, value uint32 // lengths
}

const pileBlock = 256 << 10

func (p *pile) add(k fdb.Key, v []byte) {
	n := len(p.blocks) - 1
	if n < 0 || len(p.blocks[n])+len(k)+len(v) > cap(p.blocks[n]) {
		n++
		p.blocks = append(p.blocks, make([]byte, 0, max(pileBlock, len(k)+len(v))))
	}
	b := p.blocks[n]
	p.refs = append(p.refs, pileRef{uint32(n), uint32(len(b)), uint32(len(k)), uint32(len(v))})
	p.blocks[n] = append(append(b, k...), v...)
	p.size += int64(len(k) + len(v) + 16)
}

// take adds all that o has.
func (p *pile) take(o *pile) {
	base := uint32(len(p.blocks))
	p.blocks = append(p.blocks, o.blocks...)
	for _, r := range o.refs {
		r.block += base
		p.refs = append(p.refs, r)
	}
	p.size += o.size
}

func (p *pile) key(r pileRef) []byte { return p.blocks[r.block][r.at : r.at+r.key : r.at+r.key] }

func (p *pile) value(r pileRef) []byte {
	from := r.at + r.key
	return p.blocks[r.block][from : from+r.value : from+r.value]
}

func (p *pile) sort(refs []pileRef) {
	slices.SortFunc(refs, func(a, b pileRef) int { return bytes.Compare(p.key(a), p.key(b)) })
}

// share is a part of a run: all entries with keys in some range, not sorted yet.
type share struct {
	of   *pile
	refs []pileRef
}

const (
	shareSize = 8 << 20
	perShare  = 32 // keys that are looked at to find the ranges
)

// divide cuts the pile into shares of about the same size, which have different ranges.
func (p *pile) divide() []share {
	n := int(p.size/shareSize) + 1
	if n == 1 {
		return []share{{p, p.refs}}
	}
	sample := make([]pileRef, 0, n*perShare)
	for i := range n * perShare {
		sample = append(sample, p.refs[i*len(p.refs)/(n*perShare)])
	}
	p.sort(sample)
	bounds := make([][]byte, 0, n-1)
	for i := 1; i < n; i++ {
		bounds = append(bounds, p.key(sample[i*perShare]))
	}
	out := make([]share, n)
	for i := range out {
		out[i] = share{p, make([]pileRef, 0, len(p.refs)/n*5/4)}
	}
	for _, r := range p.refs {
		i, same := slices.BinarySearchFunc(bounds, p.key(r), bytes.Compare)
		if same {
			i++
		}
		out[i].refs = append(out[i].refs, r)
	}
	p.refs = nil
	return slices.DeleteFunc(out, func(s share) bool { return len(s.refs) == 0 })
}

// keep adds entries to those that wait. If they are too many, they become a run.
func (l *Load) keep(p *pile) {
	if len(p.refs) == 0 {
		return
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	l.pile.take(p)
	if l.pile.size > LoadMemory.Load()/max(loads.Load(), 1)/2 {
		l.divide()
	}
}

// divide makes a run of the entries that wait. l.mu is held.
func (l *Load) divide() {
	if len(l.pile.refs) > 0 {
		l.sorted++
		l.shares = append(l.shares, l.pile.divide()...)
		l.pile = &pile{}
	}
}

// nextShare returns a part of a run to be stored, or false if there is none.
func (l *Load) nextShare() (s share, ok bool) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if len(l.shares) == 0 {
		return s, false
	}
	s, l.shares = l.shares[0], l.shares[1:]
	return s, true
}

// storeShare stores the entries in order.
func (l *Load) storeShare(s share) error {
	s.of.sort(s.refs)
	for i, r := range s.refs {
		if i > 0 && bytes.Equal(s.of.key(r), s.of.key(s.refs[i-1])) {
			l.mu.Lock()
			l.twice++
			l.mu.Unlock()
		}
	}
	limit := maxCopy
	for refs := s.refs; len(refs) > 0; {
		n, bytes, attempts := 0, 0, 0
		if err := l.w.step(func(t *Txn) error {
			if l.Charge != nil {
				l.Charge(t)
			}
			if attempts++; attempts > 1 {
				limit = max(limit/2, 1)
			}
			weight := 0
			for n, bytes = 0, 0; n < len(refs) && bytes < limit && weight < 4*limit; n++ {
				k, v := s.of.key(refs[n]), s.of.value(refs[n])
				t.tr.SetQuietly(k, v)
				bytes += len(k) + len(v)
				weight += weigh(len(k), len(v))
			}
			t.dirty = true
			t.written += bytes
			return nil
		}); err != nil {
			return err
		}
		refs = refs[n:]
		l.crowd.Did.Add(int64(bytes))
	}
	return nil
}
