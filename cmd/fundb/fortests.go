package main

import (
	"fmt"
	"net"
	"net/http"
	"os"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	fundb "github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/sql"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// testEnvironment is what the environment variables FUNDB_TEST_... say. test/README.md
// describes them. Without them it does nothing.
type testEnvironment struct {
	idle bool          // no work in the background
	keep time.Duration // of tenants without connections
}

func readTestEnvironment() (e testEnvironment, err error) {
	if os.Getenv("FUNDB_TEST_PARALLEL") != "" {
		sql.ParallelCost = 0
	}
	if os.Getenv("FUNDB_TEST_LONG") != "" {
		fdb.EarlyPast = true
	}
	if os.Getenv("FUNDB_TEST_SMALL") != "" {
		store.LargestCluster, fdb.PastBits, store.KeptPast = 64, 21, 5_000_000
		e.keep = 2 * time.Second
	}
	if s := os.Getenv("FUNDB_TEST_EVENT_CLOCK"); s != "" {
		if sql.EventClock, err = time.ParseDuration(s); err != nil {
			return e, fmt.Errorf("FUNDB_TEST_EVENT_CLOCK: %w", err)
		}
	}
	e.idle = os.Getenv("FUNDB_TEST_IDLE") != ""
	return e, nil
}

// listen lets tests look into the server.
func (testEnvironment) listen(db *store.DB) error {
	at := os.Getenv("FUNDB_TEST_LISTEN")
	if at == "" {
		return nil
	}
	l, err := net.Listen("tcp", at)
	if err != nil {
		return fmt.Errorf("FUNDB_TEST_LISTEN: %w", err)
	}
	go http.Serve(l, &fundb.Probe{DB: db})
	return nil
}
