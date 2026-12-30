package export

import (
	"bytes"
	"fmt"
	"io"
	"runtime"
	"sync"

	"github.com/klauspost/compress/gzip"
	"github.com/klauspost/compress/zstd"
)

// blockSize is how much is compressed at once.
const blockSize = 1 << 20

// packer compresses a stream. It cuts it into blocks that are compressed at the same time
// and become members of a gzip file, or frames of a zstd one, whose concatenation is a
// file of that kind too.
type packer struct {
	to    io.Writer
	kind  Compression
	level int
	buf   []byte
	taken int64 // bytes that came in

	queue chan chan []byte // blocks in their order
	done  chan struct{}
	zstd  *zstd.Encoder

	mu   sync.Mutex
	err  error
	sent int64 // bytes that went out
}

// spare has buffers of blocks.
var spare = sync.Pool{New: func() any { return make([]byte, 0, blockSize+blockSize/8) }}

func compressed(to io.Writer, kind Compression, level int) (*packer, error) {
	p := &packer{to: to, kind: kind, level: level, buf: spare.Get().([]byte)[:0]}
	switch kind {
	case None, "":
		p.kind = None
	case Gzip:
		if level == 0 {
			p.level = gzip.DefaultCompression
		}
		if _, err := gzip.NewWriterLevel(io.Discard, p.level); err != nil {
			return nil, err
		}
	case Zstd:
		z, err := newZstd(level)
		if err != nil {
			return nil, err
		}
		p.zstd = z
	default:
		return nil, fmt.Errorf("compression %s is not possible here", kind)
	}
	p.queue, p.done = make(chan chan []byte, runtime.GOMAXPROCS(0)), make(chan struct{})
	go p.send()
	return p, nil
}

func newZstd(level int) (*zstd.Encoder, error) {
	o := []zstd.EOption{zstd.WithEncoderCRC(true)}
	if level > 0 {
		o = append(o, zstd.WithEncoderLevel(zstd.EncoderLevelFromZstd(level)))
	}
	return zstd.NewWriter(nil, o...)
}

// send writes the blocks. After an error it only empties the queue.
func (p *packer) send() {
	defer close(p.done)
	for c := range p.queue {
		b := <-c
		if p.failure() == nil {
			n, err := p.to.Write(b)
			p.mu.Lock()
			p.sent += int64(n)
			p.err = err
			p.mu.Unlock()
		}
		spare.Put(b[:0]) //nolint:staticcheck // it is about the buffer
	}
}

func (p *packer) failure() error {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.err
}

func (p *packer) Write(b []byte) (int, error) {
	n := len(b)
	for len(b) > 0 {
		take := min(len(b), max(blockSize-len(p.buf), 0))
		p.buf, b = append(p.buf, b[:take]...), b[take:]
		if len(p.buf) >= blockSize {
			if err := p.flush(); err != nil {
				return 0, err
			}
		}
	}
	p.taken += int64(n)
	return n, nil
}

// flush hands the block over. It waits if too many are under way.
func (p *packer) flush() error {
	if err := p.failure(); err != nil {
		return err
	}
	c, block := make(chan []byte, 1), p.buf
	p.buf = spare.Get().([]byte)[:0]
	if p.kind == None {
		c <- block
	} else {
		go func() { c <- p.pack(block) }()
	}
	p.queue <- c
	return nil
}

func (p *packer) pack(block []byte) []byte {
	defer spare.Put(block[:0]) //nolint:staticcheck // it is about the buffer
	if p.kind == Zstd {
		return p.zstd.EncodeAll(block, spare.Get().([]byte)[:0])
	}
	return zip(block, p.level, spare.Get().([]byte)[:0])
}

// zip appends block as gzip to out.
func zip(block []byte, level int, out []byte) []byte {
	b := bytes.NewBuffer(out)
	z, _ := gzip.NewWriterLevel(b, level) // the level is known to be right
	z.Write(block)
	z.Close()
	return b.Bytes()
}

// size counts what was written and what waits, in its original size.
func (p *packer) size() int64 {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.kind == None {
		return p.taken
	}
	return p.sent
}

func (p *packer) finish() error {
	if p.queue == nil {
		return p.failure()
	}
	var err error
	if len(p.buf) > 0 || p.taken == 0 && p.kind != None { // an empty file has a valid format too
		err = p.flush()
	}
	p.stop()
	if err == nil {
		err = p.failure()
	}
	return err
}

func (p *packer) stop() {
	if p.queue == nil {
		return
	}
	close(p.queue)
	<-p.done
	p.queue = nil
	if p.zstd != nil {
		p.zstd.Close()
	}
}
