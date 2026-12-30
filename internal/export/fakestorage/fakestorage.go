// Package fakestorage is a small storage with the protocol of S3 for tests. It checks the
// signature of all requests, and can fail in many ways.
package fakestorage

import (
	"crypto/hmac"
	"crypto/md5"
	"crypto/sha256"
	"encoding/hex"
	"encoding/xml"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"slices"
	"strconv"
	"strings"
	"sync"
	"testing"
)

// The credentials it knows.
const (
	Key    = "FAKEKEY"
	Secret = "fake/Secret+Key"
	Region = "eu-test-1"
)

// Storage has buckets, the names of which are the first parts of all paths.
type Storage struct {
	URL string
	// Fail is asked before each request, and answers with an HTTP status to fail with, 0
	// to go on or -1 to do what was asked, but lose the answer.
	Fail func(r *http.Request) int

	t       testing.TB
	mu      sync.Mutex
	objects map[string][]byte
	tags    map[string]string
	header  map[string]http.Header
	uploads map[string]map[int][]byte
	started int
	calls   []string
}

// New starts one, which ends with the test.
func New(t testing.TB) *Storage { return start(t, httptest.NewServer) }

// NewTLS starts one for https with the certificate of httptest.
func NewTLS(t testing.TB) *Storage { return start(t, httptest.NewTLSServer) }

func start(t testing.TB, serve func(http.Handler) *httptest.Server) *Storage {
	s := &Storage{t: t, objects: map[string][]byte{}, tags: map[string]string{}, header: map[string]http.Header{}, uploads: map[string]map[int][]byte{}}
	h := serve(s)
	t.Cleanup(h.Close)
	s.URL = h.URL
	return s
}

// Object returns what is at bucket/name, or nil.
func (s *Storage) Object(name string) []byte {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.objects[name]
}

// Header returns that of the request which began the object.
func (s *Storage) Header(name string) http.Header {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.header[name]
}

// Put stores an object.
func (s *Storage) Put(name, content string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.objects[name], s.tags[name] = []byte(content), tag([]byte(content))
}

// Names returns those of all objects.
func (s *Storage) Names() (names []string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for n := range s.objects {
		names = append(names, n)
	}
	slices.Sort(names)
	return names
}

// Uploads returns how many uploads have begun and neither been completed nor aborted.
func (s *Storage) Uploads() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return len(s.uploads)
}

// Calls returns the requests so far, as method and path.
func (s *Storage) Calls() []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return slices.Clone(s.calls)
}

func tag(b []byte) string {
	sum := md5.Sum(b)
	return `"` + hex.EncodeToString(sum[:]) + `"`
}

// signed tells what is wrong with a request.
func signed(r *http.Request, body []byte) string {
	sum := sha256.Sum256(body)
	hash := hex.EncodeToString(sum[:])
	if r.Header.Get("X-Amz-Content-Sha256") != hash {
		return "XAmzContentSHA256Mismatch"
	}
	var credential, headers, signature string
	auth, found := strings.CutPrefix(r.Header.Get("Authorization"), "AWS4-HMAC-SHA256 ")
	for _, part := range strings.Split(auth, ", ") {
		k, v, _ := strings.Cut(part, "=")
		switch k {
		case "Credential":
			credential = v
		case "SignedHeaders":
			headers = v
		case "Signature":
			signature = v
		}
	}
	scope := strings.SplitN(credential, "/", 2)
	date := r.Header.Get("X-Amz-Date")
	if !found || len(scope) != 2 || len(date) != 16 || scope[1] != date[:8]+"/"+Region+"/s3/aws4_request" {
		return "AuthorizationHeaderMalformed"
	}
	if scope[0] != Key {
		return "InvalidAccessKeyId"
	}
	query := strings.Split(r.URL.RawQuery, "&")
	if !slices.IsSorted(query) {
		return "SignatureDoesNotMatch"
	}
	text := r.Method + "\n" + r.URL.EscapedPath() + "\n" + r.URL.RawQuery + "\n"
	list := strings.Split(headers, ";")
	for k := range r.Header {
		if k := strings.ToLower(k); strings.HasPrefix(k, "x-amz-") && !slices.Contains(list, k) {
			return "SignatureDoesNotMatch"
		}
	}
	for _, k := range list {
		v := r.Header.Get(k)
		if k == "host" {
			v = r.Host
		}
		text += k + ":" + v + "\n"
	}
	text += "\n" + headers + "\n" + hash
	all := sha256.Sum256([]byte(text))
	k := []byte("AWS4" + Secret)
	for _, part := range append(strings.Split(scope[1], "/"), "AWS4-HMAC-SHA256\n"+date+"\n"+scope[1]+"\n"+hex.EncodeToString(all[:])) {
		m := hmac.New(sha256.New, k)
		io.WriteString(m, part)
		k = m.Sum(nil)
	}
	if hex.EncodeToString(k) != signature {
		return "SignatureDoesNotMatch"
	}
	return ""
}

// ServeHTTP implements http.Handler.
func (s *Storage) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	body, err := io.ReadAll(r.Body)
	if err != nil {
		return
	}
	fail := func(status int, code string) {
		w.WriteHeader(status)
		if r.Method != http.MethodHead {
			fmt.Fprintf(w, `<?xml version="1.0"?><Error><Code>%s</Code><Message>this is %s</Message></Error>`, code, code)
		}
	}
	if code := signed(r, body); code != "" {
		s.t.Errorf("%s %s: %s", r.Method, r.URL, code)
		fail(403, code)
		return
	}
	s.mu.Lock()
	s.calls = append(s.calls, r.Method+" "+r.URL.String())
	s.mu.Unlock()
	if s.Fail != nil {
		switch status := s.Fail(r); {
		case status > 0:
			fail(status, map[int]string{307: "TemporaryRedirect", 403: "AccessDenied", 412: "PreconditionFailed", 501: "NotImplemented", 503: "SlowDown"}[status])
			return
		case status < 0:
			s.serve(httptest.NewRecorder(), r, body, func(int, string) {})
			panic(http.ErrAbortHandler)
		}
	}
	s.serve(w, r, body, fail)
}

func (s *Storage) serve(w http.ResponseWriter, r *http.Request, body []byte, fail func(int, string)) {
	s.mu.Lock()
	defer s.mu.Unlock()
	name, q := strings.TrimPrefix(r.URL.Path, "/"), r.URL.Query()
	id := q.Get("uploadId")
	parts, known := s.uploads[id]
	if id != "" && !known {
		fail(404, "NoSuchUpload")
		return
	}
	old, exists := s.objects[name]
	store := func(b []byte, tag string) bool {
		if exists && r.Header.Get("If-None-Match") == "*" {
			fail(412, "PreconditionFailed")
			return false
		}
		s.objects[name], s.tags[name] = b, tag
		return true
	}
	switch {
	case r.Method == http.MethodHead || r.Method == http.MethodGet:
		if !exists {
			fail(404, "NoSuchKey")
			return
		}
		w.Header().Set("ETag", s.tags[name])
		w.Write(old)
	case r.Method == http.MethodPost && q.Has("uploads"):
		s.started++
		id := fmt.Sprintf("upload/%d+=", s.started)
		s.uploads[id], s.header[name] = map[int][]byte{}, r.Header
		fmt.Fprintf(w, `<InitiateMultipartUploadResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><UploadId>%s</UploadId></InitiateMultipartUploadResult>`, id)
	case r.Method == http.MethodPut && id != "":
		n, _ := strconv.Atoi(q.Get("partNumber"))
		parts[n] = body
		w.Header().Set("ETag", tag(body))
	case r.Method == http.MethodPut:
		if store(body, tag(body)) {
			s.header[name] = r.Header
			w.Header().Set("ETag", tag(body))
		}
	case r.Method == http.MethodPost && id != "":
		var list struct {
			Part []struct {
				PartNumber int
				ETag       string
			}
		}
		xml.Unmarshal(body, &list)
		var all []byte
		sums := md5.New()
		for i, p := range list.Part {
			b, ok := parts[p.PartNumber]
			switch {
			case !ok || p.PartNumber != i+1 || p.ETag != tag(b):
				fail(400, "InvalidPart")
				return
			case i < len(list.Part)-1 && len(b) < 5<<20:
				fail(400, "EntityTooSmall")
				return
			}
			all = append(all, b...)
			sum := md5.Sum(b)
			sums.Write(sum[:])
		}
		if store(all, fmt.Sprintf(`"%x-%d"`, sums.Sum(nil), len(list.Part))) {
			delete(s.uploads, id)
			io.WriteString(w, `<CompleteMultipartUploadResult/>`)
		}
	case r.Method == http.MethodDelete && id != "":
		delete(s.uploads, id)
		w.WriteHeader(204)
	case r.Method == http.MethodDelete:
		delete(s.objects, name)
		w.WriteHeader(204)
	default:
		fail(405, "MethodNotAllowed")
	}
}
