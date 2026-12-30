package export

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/md5"
	"crypto/sha256"
	"encoding/hex"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"math/rand/v2"
	"net"
	"net/http"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
)

// Bucket is a Target in storage that has the protocol of Amazon S3. Files go there in
// parts while they are being written, and appear when all of them are complete.
type Bucket struct {
	// Endpoint is a URL, "" for that of Amazon in the region.
	Endpoint, Region, Name string
	// Prefix is put before all names.
	Prefix string
	// PathStyle has the bucket in the path of a URL and not in the name of the host.
	PathStyle bool
	// Key, Secret and Token are the credentials; Token is only for temporary ones.
	Key, Secret, Token string
	// Overwrite allows to replace files.
	Overwrite bool
	// Encryption is AES256 or aws:kms, "" for what the bucket has; KMSKey is for the latter.
	Encryption, KMSKey string
	// Memory is how much parts that are being sent may take, together.
	Memory int64
	// Context ends everything that is under way.
	Context context.Context
}

const (
	// firstPart is the size of a part. There can be 10000 of them, so it doubles after
	// every thousand, which is enough for the 5 TB that an object may have.
	firstPart    = 8 << 20
	partsPerSize = 1000
	mostParts    = 10000

	attempts  = 8
	firstWait = 100 * time.Millisecond
	longWait  = 10 * time.Second
	// slowest is how many bytes per second a request has to manage at least.
	slowest = 64 << 10
)

// StorageError is what the storage answered.
type StorageError struct {
	Status  int    `xml:"-"`
	Code    string `xml:"Code"`
	Message string `xml:"Message"`
}

func (e *StorageError) Error() string {
	text := "the storage answered " + strconv.Itoa(e.Status)
	if e.Code != "" {
		text += " " + e.Code
	}
	if e.Message != "" {
		text += ": " + strings.Map(func(r rune) rune {
			if r < ' ' {
				return ' '
			}
			return r
		}, fmt.Sprintf("%.300s", e.Message))
	}
	return text
}

var errLinkLocal = errors.New("addresses of the local link are not allowed")

// metadata6 is where Amazon has the metadata of a machine for IPv6.
var metadata6 = net.ParseIP("fd00:ec2::254")

// client has no redirects: a storage that answers with one was given with a wrong region.
var client = &http.Client{
	CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	Transport: &http.Transport{
		Proxy: http.ProxyFromEnvironment,
		DialContext: (&net.Dialer{Timeout: 10 * time.Second, KeepAlive: 30 * time.Second, Control: func(_, address string, _ syscall.RawConn) error {
			// Clouds have the credentials of the machine there.
			if host, _, err := net.SplitHostPort(address); err == nil {
				if ip := net.ParseIP(host); ip != nil && (ip.IsLinkLocalUnicast() || ip.IsLinkLocalMulticast() || ip.Equal(metadata6)) {
					return errLinkLocal
				}
			}
			return nil
		}}).DialContext,
		TLSHandshakeTimeout: 10 * time.Second,
		MaxIdleConnsPerHost: 32,
		IdleConnTimeout:     90 * time.Second,
	},
}

// Check tells what is wrong with the location.
func (b *Bucket) Check() error {
	if b.Name == "" || strings.ContainsAny(b.Name, "/?#@: ") {
		return errors.New("the name of the bucket is not valid")
	}
	if b.Region == "" || strings.ContainsFunc(b.Region, func(r rune) bool { return !(r == '-' || r >= '0' && r <= '9' || r >= 'a' && r <= 'z') }) {
		return errors.New("the region is not valid")
	}
	_, err := b.base()
	return err
}

// base returns the URL of the bucket.
func (b *Bucket) base() (*url.URL, error) {
	endpoint := b.Endpoint
	if endpoint == "" {
		endpoint = "https://s3." + b.Region + ".amazonaws.com"
	}
	u, err := url.Parse(endpoint)
	if err != nil || u.Scheme != "https" && u.Scheme != "http" || u.Hostname() == "" || u.User != nil || strings.Trim(u.Path, "/") != "" || u.RawQuery != "" || u.Fragment != "" {
		return nil, errors.New("the endpoint has to be a URL like https://host:port")
	}
	u.Path = "/"
	if b.PathStyle {
		u.Path = "/" + b.Name + "/"
	} else {
		u.Host = b.Name + "." + u.Host
	}
	return u, nil
}

// escaped is s as signatures need it.
func escaped(s string, slash bool) string {
	var b strings.Builder
	for i := range len(s) {
		c := s[i]
		if c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || strings.IndexByte("-_.~", c) >= 0 || c == '/' && slash {
			b.WriteByte(c)
		} else {
			fmt.Fprintf(&b, "%%%02X", c)
		}
	}
	return b.String()
}

// call sends a request and returns the answer. It tries again if that can help. again tells
// that an earlier try may have had an effect.
func (b *Bucket) call(ctx context.Context, method, name string, query, header map[string]string, body []byte) (h http.Header, answer []byte, again bool, err error) {
	sum := sha256.Sum256(body)
	hash := hex.EncodeToString(sum[:])
	wait := firstWait
	for try := 1; ; try++ {
		h, answer, err = b.once(ctx, method, name, query, header, body, hash)
		if err == nil || try == attempts || ctx.Err() != nil || !passing(err) {
			return h, answer, again, err
		}
		again = true
		select {
		case <-ctx.Done():
			return nil, nil, again, err
		case <-time.After(wait/2 + rand.N(wait)):
		}
		wait = min(2*wait, longWait)
	}
}

// passing tells whether the same request may succeed later.
func passing(err error) bool {
	var s *StorageError
	if !errors.As(err, &s) {
		return !errors.Is(err, errLinkLocal)
	}
	return s.Status == 408 || s.Status == 429 || s.Status >= 500 && s.Status != 501 || s.Code == "RequestTimeout" || s.Code == "SlowDown"
}

func (b *Bucket) once(ctx context.Context, method, name string, query, header map[string]string, body []byte, hash string) (http.Header, []byte, error) {
	ctx, cancel := context.WithTimeout(ctx, time.Minute+time.Duration(len(body)/slowest)*time.Second)
	defer cancel()
	r, err := b.request(ctx, method, name, query, header, body, hash, time.Now().UTC())
	if err != nil {
		return nil, nil, err
	}
	res, err := client.Do(r)
	if err != nil {
		var u *url.Error
		if errors.As(err, &u) {
			err = u.Err
		}
		return nil, nil, fmt.Errorf("the storage at %s cannot be reached: %w", r.URL.Host, err)
	}
	defer res.Body.Close()
	answer, err := io.ReadAll(io.LimitReader(res.Body, 1<<20))
	if err != nil {
		return nil, nil, err
	}
	failed := &StorageError{Status: res.StatusCode}
	if res.StatusCode >= 300 {
		xml.Unmarshal(answer, failed)
		return nil, nil, failed
	}
	// The answer to completing an upload begins before it is known how that ends.
	if method == http.MethodPost && bytes.Contains(answer, []byte("<Error>")) {
		xml.Unmarshal(answer, failed)
		failed.Status = 500
		return nil, nil, failed
	}
	return res.Header, answer, nil
}

// request makes a request with a signature of version 4. The hash of the body is part of
// that, so the storage notices if something else arrives.
func (b *Bucket) request(ctx context.Context, method, name string, query, header map[string]string, body []byte, hash string, now time.Time) (*http.Request, error) {
	u, err := b.base()
	if err != nil {
		return nil, err
	}
	u.Path += name
	u.RawPath = escaped(u.Path, true)
	var params []string
	for k, v := range query {
		params = append(params, escaped(k, false)+"="+escaped(v, false))
	}
	slices.Sort(params)
	u.RawQuery = strings.Join(params, "&")
	r, err := http.NewRequestWithContext(ctx, method, u.String(), bytes.NewReader(body))
	if err != nil {
		return nil, errors.New("the name of the file is not valid")
	}
	// Whatever the URL has become as text, this is what is signed.
	r.URL = u
	date := now.Format("20060102T150405Z")
	r.Header.Set("User-Agent", "FunDB")
	r.Header.Set("X-Amz-Date", date)
	r.Header.Set("X-Amz-Content-Sha256", hash)
	if b.Token != "" {
		r.Header.Set("X-Amz-Security-Token", b.Token)
	}
	for k, v := range header {
		r.Header.Set(k, v)
	}
	names := []string{"host"}
	for k := range r.Header {
		if k != "User-Agent" {
			names = append(names, strings.ToLower(k))
		}
	}
	slices.Sort(names)
	canonical := method + "\n" + u.RawPath + "\n" + u.RawQuery + "\n"
	for _, k := range names {
		v := r.Header.Get(k)
		if k == "host" {
			v = u.Host
		}
		canonical += k + ":" + strings.TrimSpace(v) + "\n"
	}
	signed := strings.Join(names, ";")
	canonical += "\n" + signed + "\n" + hash
	scope := date[:8] + "/" + b.Region + "/s3/aws4_request"
	sum := sha256.Sum256([]byte(canonical))
	key := []byte("AWS4" + b.Secret)
	for _, part := range []string{date[:8], b.Region, "s3", "aws4_request", "AWS4-HMAC-SHA256\n" + date + "\n" + scope + "\n" + hex.EncodeToString(sum[:])} {
		m := hmac.New(sha256.New, key)
		m.Write([]byte(part))
		key = m.Sum(nil)
	}
	r.Header.Set("Authorization", "AWS4-HMAC-SHA256 Credential="+b.Key+"/"+scope+", SignedHeaders="+signed+", Signature="+hex.EncodeToString(key))
	return r, nil
}

// Create implements Target.
func (b *Bucket) Create(name string) (File, error) {
	name = b.Prefix + name
	if !b.Overwrite {
		if _, err := b.look(b.Context, name); err == nil {
			return nil, ErrExists
		} else if !absent(err) {
			return nil, err
		}
	}
	ctx, cancel := context.WithCancel(b.Context)
	f := &object{b: b, name: name, ctx: ctx, cancel: cancel, size: firstPart}
	f.room = sync.NewCond(&f.mu)
	return f, nil
}

// look returns the ETag of an object.
func (b *Bucket) look(ctx context.Context, name string) (string, error) {
	h, _, _, err := b.call(ctx, http.MethodHead, name, nil, nil, nil)
	return h.Get("Etag"), err
}

// absent tells whether err means that there is no object. Whoever may write but not read
// gets 403 instead of 404; if there is one after all, writing it fails at the end.
func absent(err error) bool {
	var s *StorageError
	return errors.As(err, &s) && (s.Status == 404 || s.Status == 403)
}

// object is a file in a bucket.
type object struct {
	b      *Bucket
	name   string
	ctx    context.Context
	cancel context.CancelFunc
	buf    []byte
	size   int // of the next part
	parts  int
	upload string // its id, "" as long as there is only buf
	sent   sync.WaitGroup
	done   bool   // it is there
	doubt  string // the ETag it has if Commit has failed only for lack of an answer
	free   [][]byte

	mu    sync.Mutex
	room  *sync.Cond
	held  int64 // bytes under way
	etags []string
	err   error
}

func (o *object) failure() error {
	o.mu.Lock()
	defer o.mu.Unlock()
	return o.err
}

func (o *object) Write(p []byte) (int, error) {
	if err := o.failure(); err != nil {
		return 0, err
	}
	n := len(p)
	for len(p) > 0 {
		take := min(len(p), o.size-len(o.buf))
		if o.buf == nil {
			o.buf = o.space()
		}
		if o.buf, p = append(o.buf, p[:take]...), p[take:]; len(o.buf) == o.size {
			if err := o.part(); err != nil {
				return 0, err
			}
		}
	}
	return n, nil
}

func (o *object) space() []byte {
	o.mu.Lock()
	defer o.mu.Unlock()
	if n := len(o.free); n > 0 {
		b := o.free[n-1]
		o.free = o.free[:n-1]
		return b[:0]
	}
	return nil
}

func (o *object) encryption() map[string]string {
	h := map[string]string{}
	if o.b.Encryption != "" {
		h["X-Amz-Server-Side-Encryption"] = o.b.Encryption
		if o.b.KMSKey != "" {
			h["X-Amz-Server-Side-Encryption-Aws-Kms-Key-Id"] = o.b.KMSKey
		}
	}
	return h
}

// part begins to send buf. As many parts are under way as there are ready and memory
// allows, so a faster query uses more connections.
func (o *object) part() error {
	if o.upload == "" {
		_, answer, _, err := o.b.call(o.ctx, http.MethodPost, o.name, map[string]string{"uploads": ""}, o.encryption(), nil)
		var x struct{ UploadId string }
		if err == nil {
			if err = xml.Unmarshal(answer, &x); err != nil || x.UploadId == "" {
				err = errors.New("the storage began no upload")
			}
		}
		if err != nil {
			return err
		}
		o.upload = x.UploadId
	}
	if o.parts == mostParts {
		return errors.New("the file is too large; use MAX_FILE_SIZE")
	}
	b := o.buf
	o.buf = nil
	n := o.parts
	if o.parts++; o.parts%partsPerSize == 0 {
		o.size *= 2
	}
	o.mu.Lock()
	for o.err == nil && o.held > 0 && o.held+int64(len(b)) > max(o.b.Memory, 4*firstPart) {
		o.room.Wait()
	}
	if o.err != nil {
		o.mu.Unlock()
		return o.err
	}
	o.held += int64(len(b))
	o.etags = append(o.etags, "")
	o.mu.Unlock()
	o.sent.Go(func() {
		h, _, _, err := o.b.call(o.ctx, http.MethodPut, o.name, map[string]string{"partNumber": strconv.Itoa(n + 1), "uploadId": o.upload}, nil, b)
		o.mu.Lock()
		defer o.mu.Unlock()
		o.held -= int64(len(b))
		if o.etags[n] = h.Get("Etag"); err == nil && o.etags[n] == "" {
			err = errors.New("the storage did not confirm a part")
		}
		if err != nil && o.err == nil {
			o.err = err
			o.cancel()
		}
		if cap(b) >= firstPart && len(o.free) < 4 {
			o.free = append(o.free, b)
		}
		o.room.Broadcast()
	})
	return nil
}

// Close implements File. A file with a single part is sent by Commit.
func (o *object) Close() error {
	if o.upload == "" {
		return nil
	}
	if len(o.buf) > 0 {
		if err := o.part(); err != nil {
			return err
		}
	}
	o.sent.Wait()
	return o.failure()
}

// Commit implements File. If there is an object by now, it fails.
func (o *object) Commit() error {
	method, query, header, body := http.MethodPut, map[string]string(nil), o.encryption(), o.buf
	var tag string // that the object will have, if it is not encrypted with a key
	if o.upload == "" {
		sum := md5.Sum(body)
		tag = hex.EncodeToString(sum[:])
	} else {
		all := md5.New()
		var x bytes.Buffer
		x.WriteString(`<CompleteMultipartUpload xmlns="http://s3.amazonaws.com/doc/2006-03-01/">`)
		for i, t := range o.etags {
			if sum, err := hex.DecodeString(strings.Trim(t, `"`)); err == nil {
				all.Write(sum)
			}
			fmt.Fprintf(&x, "<Part><PartNumber>%d</PartNumber><ETag>", i+1)
			xml.EscapeText(&x, []byte(t))
			x.WriteString("</ETag></Part>")
		}
		x.WriteString("</CompleteMultipartUpload>")
		tag = hex.EncodeToString(all.Sum(nil)) + "-" + strconv.Itoa(len(o.etags))
		method, query, header, body = http.MethodPost, map[string]string{"uploadId": o.upload}, map[string]string{}, x.Bytes()
	}
	if !o.b.Overwrite {
		header["If-None-Match"] = "*"
	}
	_, _, again, err := o.b.call(o.ctx, method, o.name, query, header, body)
	var s *StorageError
	if errors.As(err, &s) && s.Status == 501 && !o.b.Overwrite { // it does not know the condition
		delete(header, "If-None-Match")
		if _, e := o.b.look(o.ctx, o.name); e == nil {
			return ErrExists
		}
		_, _, again, err = o.b.call(o.ctx, method, o.name, query, header, body)
	}
	if err != nil && again && errors.As(err, &s) && (s.Status == 412 || s.Status == 404) {
		// Perhaps an earlier try has succeeded and only the answer was lost.
		if t, e := o.b.look(o.ctx, o.name); e == nil && strings.Trim(t, `"`) == tag {
			err = nil
		}
	}
	if errors.As(err, &s) && err != nil && s.Status == 412 {
		return ErrExists
	}
	if err != nil {
		if !errors.As(err, &s) {
			o.doubt = tag
		}
		return err
	}
	o.done, o.buf = true, nil
	return nil
}

// Abort implements File.
func (o *object) Abort() {
	o.cancel()
	o.sent.Wait()
	o.buf, o.free = nil, nil
	if !o.done && o.upload == "" && o.doubt == "" {
		return
	}
	// The statement may have ended because of its context.
	ctx, cancel := context.WithTimeout(context.WithoutCancel(o.b.Context), 15*time.Second)
	defer cancel()
	if o.doubt != "" {
		tag, err := o.b.look(ctx, o.name)
		o.done = err == nil && strings.Trim(tag, `"`) == o.doubt
	}
	if o.done {
		o.b.call(ctx, http.MethodDelete, o.name, nil, nil, nil)
		return
	}
	if o.upload == "" {
		return
	}
	o.b.call(ctx, http.MethodDelete, o.name, map[string]string{"uploadId": o.upload}, nil, nil)
}
