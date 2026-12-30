package export

import (
	"bytes"
	"context"
	"errors"
	"math/rand/v2"
	"net/http"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/export/fakestorage"
)

func bucketOf(s *fakestorage.Storage) *Bucket {
	return &Bucket{Endpoint: s.URL, Region: fakestorage.Region, Name: "b", Prefix: "some dir/", PathStyle: true, Key: fakestorage.Key, Secret: fakestorage.Secret, Context: context.Background()}
}

// The example in Amazon's documentation of the signatures.
func TestSignature(t *testing.T) {
	b := &Bucket{Endpoint: "https://s3.amazonaws.com", Region: "us-east-1", Name: "examplebucket", Key: "AKIAIOSFODNN7EXAMPLE", Secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"}
	r, err := b.request(context.Background(), "GET", "test.txt", nil, map[string]string{"Range": "bytes=0-9"}, nil,
		"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", time.Date(2013, 5, 24, 0, 0, 0, 0, time.UTC))
	if err != nil {
		t.Fatal(err)
	}
	if got := r.Header.Get("Authorization"); !strings.HasSuffix(got, "SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41") {
		t.Error(got)
	}
}

func noise(n int) []byte {
	b, r := make([]byte, n), rand.New(rand.NewPCG(1, 2))
	for i := range b {
		b[i] = byte(r.Uint32())
	}
	return b
}

// put writes a file in pieces and commits it.
func put(b *Bucket, name string, content []byte) (File, error) {
	f, err := b.Create(name)
	if err != nil {
		return nil, err
	}
	for p := range slices.Chunk(content, 1<<20) {
		if _, err := f.Write(p); err != nil {
			return f, err
		}
	}
	if err := f.Close(); err != nil {
		return f, err
	}
	return f, f.Commit()
}

func TestBucket(t *testing.T) {
	s := fakestorage.New(t)
	b := bucketOf(s)
	for name, n := range map[string]int{"empty": 0, "ä +%&?=/ü.txt": 1000, "one": firstPart - 1, "two": firstPart, "more": 5*firstPart + 7} {
		content := noise(n)
		if _, err := put(b, name, content); err != nil {
			t.Fatal(name, err)
		}
		if !bytes.Equal(s.Object("b/some dir/"+name), content) {
			t.Error(name, "differs")
		}
		if _, err := b.Create(name); !errors.Is(err, ErrExists) {
			t.Error(name, err)
		}
	}
	b.Overwrite, b.Encryption, b.KMSKey, b.Token = true, "aws:kms", "k", "tok"
	for _, n := range []int{10, 2 * firstPart} {
		if _, err := put(b, "one", noise(n)); err != nil || len(s.Object("b/some dir/one")) != n {
			t.Error(err)
		}
		if h := s.Header("b/some dir/one"); h.Get("X-Amz-Server-Side-Encryption") != "aws:kms" || h.Get("X-Amz-Server-Side-Encryption-Aws-Kms-Key-Id") != "k" || h.Get("X-Amz-Security-Token") != "tok" {
			t.Error(h)
		}
	}
	if s.Uploads() != 0 {
		t.Error("uploads remain")
	}
}

// Nothing remains of what is aborted, before or after Commit.
func TestBucketAbort(t *testing.T) {
	s := fakestorage.New(t)
	b := bucketOf(s)
	for _, n := range []int{10, 3 * firstPart} {
		f, err := b.Create("f")
		if err != nil {
			t.Fatal(err)
		}
		if _, err := f.Write(noise(n)); err != nil {
			t.Fatal(err)
		}
		f.Abort()
		if f, err = put(b, "f", noise(n)); err != nil {
			t.Fatal(err)
		}
		f.Abort()
		if len(s.Names()) > 0 || s.Uploads() > 0 {
			t.Error(s.Names(), s.Uploads())
		}
	}
}

func TestBucketFailures(t *testing.T) {
	content := noise(3*firstPart + 1)
	part := func(r *http.Request) bool { return r.URL.Query().Has("partNumber") }
	complete := func(r *http.Request) bool { return r.Method == "POST" && r.URL.Query().Has("uploadId") }
	single := func(r *http.Request) bool { return r.Method == "PUT" && !part(r) }
	cases := []struct {
		name   string
		size   int
		which  func(*http.Request) bool
		status int
		times  int
		want   string // the error
	}{
		{"part again", 0, part, 503, 3, ""},
		{"part lost", 0, part, -1, 2, ""},
		{"part denied", 0, part, 403, 99, "the storage answered 403 AccessDenied: this is AccessDenied"},
		{"complete again", 0, complete, 500, 2, ""},
		{"complete lost", 0, complete, -1, 1, ""},
		{"complete denied", 0, complete, 403, 99, "the storage answered 403 AccessDenied: this is AccessDenied"},
		{"complete without condition", 0, complete, 501, 1, ""},
		{"single again", 10, single, 503, 2, ""},
		{"single lost", 10, single, -1, 1, ""},
		{"single without condition", 10, single, 501, 1, ""},
		{"single redirected", 10, single, 307, 99, "the storage answered 307 TemporaryRedirect: this is TemporaryRedirect"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			s := fakestorage.New(t)
			left := make(chan bool, 100)
			for range c.times {
				left <- true
			}
			s.Fail = func(r *http.Request) int {
				if c.which(r) {
					select {
					case <-left:
						return c.status
					default:
					}
				}
				return 0
			}
			content := content
			if c.size > 0 {
				content = content[:c.size]
			}
			f, err := put(bucketOf(s), "f", content)
			if c.want != "" {
				if err == nil || err.Error() != c.want {
					t.Error(err)
				}
				f.Abort()
				if len(s.Names()) > 0 {
					t.Error("there is an object")
				}
			} else if err != nil {
				t.Error(err)
			} else if !bytes.Equal(s.Object("b/some dir/f"), content) {
				t.Error("differs")
			}
			if s.Uploads() > 0 {
				t.Error("an upload remains")
			}
		})
	}
	t.Run("appeared", func(t *testing.T) {
		for _, n := range []int{10, 2 * firstPart} {
			s := fakestorage.New(t)
			f, err := bucketOf(s).Create("f")
			if err != nil {
				t.Fatal(err)
			}
			s.Put("b/some dir/f", "other")
			f.Write(noise(n))
			if err := f.Close(); err != nil {
				t.Fatal(err)
			}
			if err := f.Commit(); !errors.Is(err, ErrExists) {
				t.Error(err)
			}
			f.Abort()
			if string(s.Object("b/some dir/f")) != "other" || s.Uploads() > 0 {
				t.Error("the other object is gone")
			}
		}
	})
	t.Run("canceled", func(t *testing.T) {
		s := fakestorage.New(t)
		b := bucketOf(s)
		ctx, cancel := context.WithCancel(context.Background())
		b.Context = ctx
		s.Fail = func(r *http.Request) int {
			if part(r) {
				cancel()
				return 503
			}
			return 0
		}
		f, err := put(b, "f", content)
		if !errors.Is(err, context.Canceled) && err == nil {
			t.Error(err)
		}
		f.Abort()
		if s.Uploads() > 0 {
			t.Error("an upload remains")
		}
	})
}

func TestBucketAddresses(t *testing.T) {
	for _, address := range []string{"http://169.254.169.254", "http://[fe80::1]", "http://[::ffff:169.254.169.254]", "http://[fd00:ec2::254]"} {
		b := &Bucket{Endpoint: address, Region: "r", Name: "b", PathStyle: true, Key: "k", Secret: "s", Context: context.Background()}
		if _, err := b.Create("f"); !errors.Is(err, errLinkLocal) {
			t.Error(address, err)
		}
	}
	for endpoint, good := range map[string]bool{"": true, "https://h": true, "http://h:1": true, "https://h/path": false, "file:///x": false, "https://u:p@h": false, "h": false, "https://h?x": false} {
		if err := (&Bucket{Endpoint: endpoint, Region: "r-1", Name: "b"}).Check(); (err == nil) != good {
			t.Error(endpoint, err)
		}
	}
	for _, b := range []Bucket{{Region: "r"}, {Region: "r", Name: "a/b"}, {Region: "R 1", Name: "a"}, {Name: "a"}} {
		if b.Check() == nil {
			t.Error(b)
		}
	}
}
