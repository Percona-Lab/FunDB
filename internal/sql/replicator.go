package sql

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"errors"
	"fmt"
	"log/slog"
	"os"
	"strings"
	"sync"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Replicator takes part in replicating from other servers. Every FunDB server
// has one. It looks for channels that nobody works on, or whose server has been
// silent for too long.
type Replicator struct {
	db      *store.DB
	global  *Settings
	server  string // unique
	address string // for people
	key     []byte // that seals passwords, nil if there is none
	seen    map[string]*sighting
	workers map[string]*replicaWorker
}

// sighting is when a channel's server was last heard of, by the local clock.
type sighting struct {
	epoch, beat int64
	at          time.Time
}

const (
	replicaBeat = time.Second
	// replicaSilence is how long the server that works on a channel may be
	// silent before others take over.
	replicaSilence = 6 * time.Second
)

// NewReplicator returns the replicator of a server that clients reach at address.
func NewReplicator(db *store.DB, global *Settings, address string) *Replicator {
	host, _ := os.Hostname()
	return &Replicator{db: db, global: global, server: rand.Text(), address: host + " (" + address + ")", key: global.Secret,
		seen: map[string]*sighting{}, workers: map[string]*replicaWorker{}}
}

// Run works until done is closed. It then gives up its channels, so that others
// need not wait.
func (r *Replicator) Run(done <-chan struct{}) {
	t := time.NewTicker(replicaBeat)
	defer t.Stop()
	for {
		if err := r.look(); err != nil {
			slog.Warn("cannot look after replication", "error", err)
		}
		select {
		case <-t.C:
			continue
		case <-done:
		}
		for _, w := range r.workers {
			w.stop()
			if _, err := r.db.Claim(&w.channel, ""); err != nil && !errors.Is(err, store.ErrNotClaimed) {
				slog.Warn("cannot give up a replication channel", "error", err)
			}
		}
		return
	}
}

// look starts and stops work as the channels demand.
func (r *Replicator) look() error {
	list, _, err := r.db.Replication()
	if err != nil {
		return err
	}
	known := map[string]bool{}
	for _, c := range list {
		known[c.Name] = true
		w := r.workers[c.Name]
		if w != nil && (w.ended() || !c.Source.Running || c.Source.Version != w.channel.Source.Version || c.Claim != w.channel.Claim) {
			w.stop()
			delete(r.workers, c.Name)
			if c.Claim == w.channel.Claim {
				if c.Claim, err = r.db.Claim(c, ""); err != nil && !errors.Is(err, store.ErrNotClaimed) {
					return err
				}
				if err != nil {
					continue
				}
			}
			w = nil
		}
		if w != nil {
			if err := w.report(); err != nil && !errors.Is(err, store.ErrNotClaimed) {
				slog.Warn("cannot report on a replication channel", "error", err)
			}
			continue
		}
		if !c.Source.Running || !r.free(c) {
			continue
		}
		claim, err := r.db.Claim(c, r.server)
		if errors.Is(err, store.ErrNotClaimed) {
			continue
		} else if err != nil {
			return err
		}
		slog.Info("replicating", "channel", c.Name, "source", fmt.Sprintf("%s:%d", c.Source.Host, c.Source.Port), "epoch", claim.Epoch)
		c.Claim = claim
		c.Status = store.ReplicaStatus{Beat: c.Status.Beat, Epoch: claim.Epoch, Server: r.address, State: "Connecting to source", Behind: -1,
			AsOf: c.Status.AsOf, Connects: c.Status.Connects, Failures: c.Status.Failures}
		w = &replicaWorker{r: r, channel: *c, status: c.Status, finished: make(chan struct{})}
		w.ctx, w.cancel = context.WithCancel(context.Background())
		r.workers[c.Name] = w
		r.global.working.Store(c.Name, w)
		if err := w.report(); err != nil {
			slog.Warn("cannot report on a replication channel", "error", err)
		}
		go w.run()
	}
	for name, w := range r.workers {
		if !known[name] {
			w.stop()
			delete(r.workers, name)
		}
	}
	return nil
}

// free tells whether nobody works on c.
func (r *Replicator) free(c *store.Channel) bool {
	if c.Claim.Server == "" || c.Claim.Server == r.server {
		return true
	}
	s := r.seen[c.Name]
	if s == nil || s.epoch != c.Claim.Epoch || s.beat != c.Status.Beat {
		r.seen[c.Name] = &sighting{c.Claim.Epoch, c.Status.Beat, time.Now()}
		return false
	}
	return time.Since(s.at) > replicaSilence
}

// replicaWorker replicates one channel while this server has it.
type replicaWorker struct {
	r        *Replicator
	channel  store.Channel // only the worker itself uses the position
	ctx      context.Context
	cancel   context.CancelFunc
	finished chan struct{}
	beats    int64 // since it has begun

	mu     sync.Mutex
	status store.ReplicaStatus
	progress

	*applier
}

func (w *replicaWorker) ended() bool {
	select {
	case <-w.finished:
		return true
	default:
		return false
	}
}

func (w *replicaWorker) stop() {
	w.cancel()
	<-w.finished
	w.r.global.working.CompareAndDelete(w.channel.Name, w)
}

// Replicates tells whether this server works on a channel.
func (g *Settings) Replicates(channel string) bool {
	_, works := g.working.Load(channel)
	return works
}

// say changes the status that is reported.
func (w *replicaWorker) say(fn func(s *store.ReplicaStatus)) {
	w.mu.Lock()
	defer w.mu.Unlock()
	fn(&w.status)
}

func (w *replicaWorker) report() error {
	w.mu.Lock()
	w.settle(time.Now())
	s := w.status
	c := &store.Channel{Name: w.channel.Name, Claim: w.channel.Claim}
	w.mu.Unlock()
	w.beats++ // others read w.channel at the same time
	s.Beat, s.Epoch, s.Server = w.channel.Status.Beat+w.beats, w.channel.Claim.Epoch, w.r.address
	c.Status = s
	return w.r.db.Report(c)
}

// applyError is a reason to stop replicating until somebody has looked at it.
type applyError struct{ error }

func (e applyError) Unwrap() error { return e.error }

func (w *replicaWorker) run() {
	defer close(w.finished)
	defer w.cancel()
	defer w.r.global.working.CompareAndDelete(w.channel.Name, w)
	defer func() {
		if p := recover(); p != nil {
			slog.Error("panic while replicating", "channel", w.channel.Name, "panic", p, "stack", stack())
			w.fail(errors.New("internal error; see the server log"))
		}
	}()
	w.applier = newApplier(w)
	defer w.applier.session.Close()
	for w.ctx.Err() == nil {
		err := w.follow()
		var stop applyError
		switch {
		case w.ctx.Err() != nil:
			return
		case errors.Is(err, errCopyAgain):
			continue
		case errors.Is(err, store.ErrNotClaimed):
			slog.Warn("replication channel was taken over", "channel", w.channel.Name)
			return
		case errors.As(err, &stop):
			w.fail(stop.error)
			return
		}
		slog.Warn("replication is interrupted", "channel", w.channel.Name, "error", err.Error()) // without the stack
		w.say(func(s *store.ReplicaStatus) {
			s.Failures++
			s.Connected, s.State = false, "Reconnecting after a failed source event read"
			s.Error, s.Code, s.ErrorAt = err.Error(), errorCode(err, 2003), time.Now().Unix()
		})
		select {
		case <-w.ctx.Done():
		case <-time.After(time.Duration(max(w.channel.Source.Retry, 1)) * time.Second):
		}
	}
}

func errorCode(err error, dflt uint16) uint16 {
	var my *mysql.MyError
	if errors.As(err, &my) {
		return my.Code
	}
	return dflt
}

// fail stops the channel because of an error.
func (w *replicaWorker) fail(err error) {
	slog.Error("replication stopped", "channel", w.channel.Name, "error", err.Error())
	for w.ctx.Err() == nil {
		e := w.r.db.ChangeChannel(w.channel.Name, func(c *store.Channel, _ *string) (*store.Channel, error) {
			if c == nil || c.Claim != w.channel.Claim {
				return c, store.ErrNotClaimed
			}
			c.Source.Running = false
			c.Position.Error, c.Position.Code, c.Position.Failed = err.Error(), errorCode(err, 1105), time.Now().Unix()
			return c, nil
		})
		if e == nil || errors.Is(e, store.ErrNotClaimed) {
			return
		}
		time.Sleep(time.Second)
	}
}

// sealed marks passwords that are encrypted with the key of -secret-file.
const sealed = "sealed:"

// SecretKey turns the content of the -secret-file into the key.
func SecretKey(content []byte) []byte {
	sum := sha256.Sum256(content)
	return sum[:]
}

func sealSecret(key []byte, secret string) (string, error) {
	if key == nil || secret == "" {
		return secret, nil
	}
	a, err := cipherOf(key)
	if err != nil {
		return "", err
	}
	nonce := make([]byte, a.NonceSize())
	rand.Read(nonce)
	return sealed + base64.StdEncoding.EncodeToString(a.Seal(nonce, nonce, []byte(secret), nil)), nil
}

func openSecret(key []byte, text string) (string, error) {
	enc, isSealed := strings.CutPrefix(text, sealed)
	if !isSealed {
		return text, nil
	}
	if key == nil {
		return "", errors.New("the password of the source is encrypted, but this server was started without -secret-file")
	}
	a, err := cipherOf(key)
	if err != nil {
		return "", err
	}
	b, err := base64.StdEncoding.DecodeString(enc)
	if err != nil || len(b) < a.NonceSize() {
		return "", errors.New("the stored password of the source is damaged")
	}
	out, err := a.Open(nil, b[:a.NonceSize()], b[a.NonceSize():], nil)
	if err != nil {
		return "", errors.New("the password of the source was encrypted with another -secret-file")
	}
	return string(out), nil
}

func cipherOf(key []byte) (cipher.AEAD, error) {
	c, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	return cipher.NewGCM(c)
}
