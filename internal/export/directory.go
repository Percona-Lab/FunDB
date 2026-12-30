package export

import (
	"errors"
	"io/fs"
	"os"
)

// Directory is a Target of files on this machine. Links do not lead out of it.
type Directory struct {
	Path string
}

type localFile struct {
	*os.File
	path, name string
	closed     bool
}

// Create implements Target. Files are never replaced.
func (d Directory) Create(name string) (File, error) {
	root, err := os.OpenRoot(d.Path)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	f, err := root.OpenFile(name, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o640)
	if err != nil {
		if errors.Is(err, fs.ErrExist) {
			err = ErrExists
		}
		return nil, err
	}
	return &localFile{File: f, path: d.Path, name: name}, nil
}

func (f *localFile) Close() error {
	if f.closed {
		return nil
	}
	f.closed = true
	return f.File.Close()
}

func (f *localFile) Commit() error { return nil }

func (f *localFile) Abort() {
	f.Close()
	if root, err := os.OpenRoot(f.path); err == nil {
		root.Remove(f.name)
		root.Close()
	}
}
