// xatransfer runs the coordinator of the tests as a process of its own, which can be killed.
// Another run with the same log goes on. See scripts/xa-crash.sh.
package main

import (
	"context"
	"database/sql"
	"flag"
	"fmt"
	"os"
	"strings"
	"time"

	_ "github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/test/coordinator"
)

func main() {
	banks := flag.String("banks", "", "DSNs with a database: servers with the same data separated by commas, banks by semicolons")
	c := &coordinator.Coordinator{}
	flag.StringVar(&c.Log, "log", "decisions", "file with the decisions")
	flag.IntVar(&c.Accounts, "accounts", 20, "accounts per bank")
	flag.Float64Var(&c.Crash, "crash", 0.002, "how likely a transfer breaks off at each step")
	workers := flag.Int("workers", 8, "transfers at the same time")
	seconds := flag.Int("seconds", 10, "how long to go on")
	create := flag.Bool("create", false, "create the tables")
	verify := flag.Bool("check", false, "only finish what is left, and check")
	flag.Parse()
	die := func(err error) {
		if err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
	}
	for i, x := range strings.Split(*banks, ";") {
		b := &coordinator.Bank{Name: fmt.Sprint("bank ", i+1)}
		for _, dsn := range strings.Split(x, ",") {
			d, err := sql.Open("mysql", dsn)
			die(err)
			b.Servers = append(b.Servers, d)
		}
		if *create {
			die(b.Create(c.Accounts))
		}
		c.Banks = append(c.Banks, b)
	}
	c.ID = fmt.Sprintf("%x", time.Now().UnixNano())
	die(c.Open())
	ctx := context.Background()
	if *verify {
		die(c.Recover(ctx, func(string) bool { return true }))
		die(c.Check(ctx))
		fmt.Println("all transfers are complete")
		return
	}
	run, cancel := context.WithTimeout(ctx, time.Duration(*seconds)*time.Second)
	defer cancel()
	c.Run(run, *workers, func(err error) { fmt.Fprintln(os.Stderr, err) })
	fmt.Printf("%d transfers, %d failed, %d broken off, %d branches recovered\n", c.Done.Load(), c.Failed.Load(), c.Crashed.Load(), c.Recovered.Load())
}
