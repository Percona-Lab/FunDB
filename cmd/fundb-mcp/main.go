// Command fundb-mcp lets an AI agent on this machine work with a FunDB server. It
// speaks the Model Context Protocol on its standard input and output.
package main

import (
	"cmp"
	"context"
	"flag"
	"fmt"
	"net"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/modelcontextprotocol/go-sdk/mcp"

	"github.com/Percona-Lab/FunDB/internal/agents"
	"github.com/Percona-Lab/FunDB/internal/release"
)

func main() {
	address := flag.String("address", cmp.Or(os.Getenv("FUNDB_ADDRESS"), "127.0.0.1:3306"), "host and port of FunDB, also in FUNDB_ADDRESS")
	user := flag.String("user", cmp.Or(os.Getenv("FUNDB_USER"), "root"), "account, also in FUNDB_USER; its password is in FUNDB_PASSWORD")
	database := flag.String("database", os.Getenv("FUNDB_DATABASE"), "default database, also in FUNDB_DATABASE")
	secure := flag.String("tls", "preferred", "true: only with TLS and a certificate that this machine trusts; skip-verify: only with TLS; preferred: with TLS if the server has it; false")
	writes := flag.Bool("allow-writes", false, "offer the tool execute, which changes data")
	timeout := flag.Duration("timeout", 30*time.Second, "ends statements that take longer")
	version := flag.Bool("version", false, "print the version and end")
	flag.Usage = func() {
		fmt.Fprintf(os.Stderr, "Usage: fundb-mcp [flags]\n\nAn MCP server for AI agents, on standard input and output.\n\n")
		flag.PrintDefaults()
	}
	flag.Parse()
	if *version {
		fmt.Println(release.Describe("fundb-mcp"))
		return
	}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()
	s := agents.New(agents.Options{Address: *address, TLS: *secure, User: *user, Password: os.Getenv("FUNDB_PASSWORD"), Database: *database, Writes: *writes, Timeout: *timeout, Version: release.Version,
		Dial: func(ctx context.Context) (net.Conn, error) {
			return (&net.Dialer{Timeout: 10 * time.Second}).DialContext(ctx, "tcp", *address)
		}})
	if err := s.Run(ctx, &mcp.StdioTransport{}); err != nil && ctx.Err() == nil {
		fmt.Fprintln(os.Stderr, "fundb-mcp:", err)
		os.Exit(1)
	}
}
