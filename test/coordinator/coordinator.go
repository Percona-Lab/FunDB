// Package coordinator moves money between databases with XA transactions. It is for tests:
// it keeps a log of its decisions, breaks off at any point, and later finds out what is left
// and finishes it.
package coordinator

import (
	"bufio"
	"context"
	"database/sql"
	"database/sql/driver"
	"encoding/hex"
	"errors"
	"fmt"
	"math/rand/v2"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/go-sql-driver/mysql"
)

// Bank is a database with accounts. All servers have the same data.
type Bank struct {
	Name    string
	Servers []*sql.DB
}

// Coordinator is one incarnation: those that come after it have another ID.
type Coordinator struct {
	Banks    []*Bank
	Accounts int
	ID       string
	Log      string // the file with the decisions of all incarnations
	// Crash is how likely a transfer is to be broken off at each step.
	Crash float64

	mu      sync.Mutex
	file    *os.File
	decided map[string]bool

	Done, Failed, Crashed, Recovered atomic.Int64
}

const Balance = 1000 // of each account at the start

// Create makes the tables of a bank.
func (b *Bank) Create(accounts int) error {
	for _, q := range []string{"DROP TABLE IF EXISTS ledger, account", "CREATE TABLE account (id INT PRIMARY KEY, v INT NOT NULL, KEY (v))",
		"CREATE TABLE ledger (gtrid VARCHAR(64), branch INT, account INT NOT NULL, amount INT NOT NULL, PRIMARY KEY (gtrid, branch), FOREIGN KEY (account) REFERENCES account (id))"} {
		if _, err := b.Servers[0].Exec(q); err != nil {
			return err
		}
	}
	for i := range accounts {
		if _, err := b.Servers[0].Exec("INSERT INTO account VALUES (?, ?)", i, Balance); err != nil {
			return err
		}
	}
	return nil
}

func (b *Bank) any() *sql.DB { return b.Servers[rand.IntN(len(b.Servers))] }

// Open reads the decisions of earlier incarnations.
func (c *Coordinator) Open() (err error) {
	c.decided = map[string]bool{}
	if c.file, err = os.OpenFile(c.Log, os.O_CREATE|os.O_RDWR|os.O_APPEND, 0o644); err != nil {
		return err
	}
	for r := bufio.NewScanner(c.file); r.Scan(); {
		if l := r.Text(); strings.HasPrefix(l, "commit ") && strings.HasSuffix(l, ".") {
			c.decided[l[7:len(l)-1]] = true
		}
	}
	return nil
}

func (c *Coordinator) Close() error { return c.file.Close() }

func (c *Coordinator) decide(gtrid string) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if _, err := c.file.WriteString("commit " + gtrid + ".\n"); err != nil {
		return err
	}
	c.decided[gtrid] = true
	return c.file.Sync()
}

func (c *Coordinator) commits(gtrid string) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.decided[gtrid]
}

var errCrash = errors.New("broken off")

func (c *Coordinator) crash() bool { return rand.Float64() < c.Crash }

type branch struct {
	bank *Bank
	conn *sql.Conn
	xid  string
}

// leave drops the connection without a word.
func (b *branch) leave() {
	if b.conn != nil {
		b.conn.Raw(func(any) error { return driver.ErrBadConn })
		b.conn.Close()
		b.conn = nil
	}
}

func xid(gtrid string, n int) string { return fmt.Sprintf("'%s','%d',7", gtrid, n) }

// Transfer moves an amount from one bank to another, or within one.
func (c *Coordinator) Transfer(ctx context.Context, worker, n int) error {
	gtrid := fmt.Sprintf("%s.%d.%d", c.ID, worker, n)
	from := rand.IntN(len(c.Banks))
	to := rand.IntN(len(c.Banks))
	amount := 1 + rand.IntN(20)
	list := []*branch{{bank: c.Banks[from]}, {bank: c.Banks[to]}}
	defer func() {
		for _, b := range list {
			b.leave()
		}
	}()
	account := rand.IntN(c.Accounts)
	for i, b := range list {
		if i == 1 { // both branches can be of the same bank, where they must not meet
			account = (account + 1 + rand.IntN(c.Accounts-1)) % c.Accounts
			amount = -amount
		}
		var err error
		if b.conn, err = b.bank.any().Conn(ctx); err != nil {
			return c.undo(ctx, list, err)
		}
		b.xid = xid(gtrid, i)
		// Nobody sees a deadlock between banks.
		steps := []string{"SET innodb_lock_wait_timeout=1", "XA START " + b.xid,
			fmt.Sprintf("UPDATE account SET v = v - %d WHERE id = %d", amount, account),
			fmt.Sprintf("INSERT INTO ledger VALUES ('%s', %d, %d, %d)", gtrid, i, account, -amount),
			"XA END " + b.xid}
		if rand.IntN(3) == 0 {
			steps[2] = fmt.Sprintf("SELECT v FROM account WHERE id = %d FOR UPDATE", account)
			steps = append(steps[:3:3], append([]string{fmt.Sprintf("UPDATE account SET v = v - %d WHERE id = %d", amount, account)}, steps[3:]...)...)
		}
		for _, q := range steps {
			if c.crash() {
				return errCrash
			}
			if _, err := b.conn.ExecContext(ctx, q); err != nil {
				return c.undo(ctx, list, err)
			}
		}
	}
	for _, b := range list {
		if c.crash() {
			return errCrash
		}
		if _, err := b.conn.ExecContext(ctx, "XA PREPARE "+b.xid); err != nil {
			return c.undo(ctx, list, err)
		}
		if rand.IntN(2) == 0 {
			b.leave()
		}
	}
	if c.crash() {
		return errCrash
	}
	if err := c.decide(gtrid); err != nil {
		return errCrash
	}
	for _, b := range list {
		if c.crash() {
			return errCrash
		}
		if err := c.finish(ctx, b.bank, "XA COMMIT ", b.xid); err != nil {
			return errCrash // the recovery does it
		}
	}
	return nil
}

// undo rolls all branches back that there are. What it cannot do is left to the recovery.
func (c *Coordinator) undo(ctx context.Context, list []*branch, cause error) error {
	for _, b := range list {
		if b.xid == "" {
			continue
		}
		done := false
		if b.conn != nil {
			_, err := b.conn.ExecContext(ctx, "XA ROLLBACK "+b.xid)
			done = err == nil
			b.leave()
		}
		if !done && c.finish(ctx, b.bank, "XA ROLLBACK ", b.xid) != nil {
			return errCrash
		}
	}
	// Without a clear answer a branch may still be about to be prepared.
	var my *mysql.MySQLError
	if !errors.As(cause, &my) || my.Number == 1180 {
		return errCrash
	}
	return cause
}

func (c *Coordinator) finish(ctx context.Context, b *Bank, what, xid string) error {
	_, err := b.any().ExecContext(ctx, what+xid)
	var my *mysql.MySQLError
	if errors.As(err, &my) && my.Number == 1397 { // done already, or it was never prepared
		return nil
	}
	return err
}

// Expected tells whether an error is one that a transfer can have when others are at work.
func Expected(err error) bool {
	var my *mysql.MySQLError
	return errors.As(err, &my) && (my.Number == 1205 || my.Number == 1213 || my.Number == 1613 || my.Number == 1614)
}

// Run makes transfers until ctx ends. fault gets errors that are not to be expected.
func (c *Coordinator) Run(ctx context.Context, workers int, fault func(error)) {
	var wg sync.WaitGroup
	var mu sync.Mutex
	left := map[string]bool{} // transactions that were broken off
	for w := range workers {
		wg.Go(func() {
			for n := 0; ctx.Err() == nil; n++ {
				one, cancel := context.WithTimeout(context.WithoutCancel(ctx), time.Minute)
				err := c.Transfer(one, w, n)
				cancel()
				switch {
				case err == nil:
					c.Done.Add(1)
				case errors.Is(err, errCrash):
					c.Crashed.Add(1)
					mu.Lock()
					left[fmt.Sprintf("%s.%d.%d", c.ID, w, n)] = true
					mu.Unlock()
				default:
					if c.Failed.Add(1); !Expected(err) {
						fault(err)
						time.Sleep(50 * time.Millisecond)
					}
				}
			}
		})
	}
	over := make(chan struct{})
	go func() { wg.Wait(); close(over) }()
	for done := false; !done; {
		select {
		case <-over:
			done = true
		case <-time.After(100 * time.Millisecond):
		}
		err := c.Recover(context.WithoutCancel(ctx), func(gtrid string) bool {
			mu.Lock()
			defer mu.Unlock()
			return left[gtrid] || !strings.HasPrefix(gtrid, c.ID+".")
		})
		if err != nil {
			fault(err)
		}
	}
}

// Recover finishes prepared transactions that are left over: those that were decided are
// committed, and the others rolled back.
func (c *Coordinator) Recover(ctx context.Context, over func(gtrid string) bool) error {
	for _, b := range c.Banks {
		rows, err := b.any().QueryContext(ctx, "XA RECOVER CONVERT XID")
		if err != nil {
			return err
		}
		var list []string
		for rows.Next() {
			var format, global, bqual int
			var data string
			if err := rows.Scan(&format, &global, &bqual, &data); err != nil {
				rows.Close()
				return err
			}
			x, err := hex.DecodeString(strings.TrimPrefix(data, "0x"))
			if err != nil || len(x) != global+bqual {
				rows.Close()
				return fmt.Errorf("bad XID: %s", data)
			}
			if format == 7 && over(string(x[:global])) {
				list = append(list, string(x[:global]), string(x[global:]))
			}
		}
		if err := rows.Err(); err != nil {
			return err
		}
		for i := 0; i < len(list); i += 2 {
			what := "XA ROLLBACK "
			if c.commits(list[i]) {
				what = "XA COMMIT "
			}
			if err := c.finish(ctx, b, what, "'"+list[i]+"','"+list[i+1]+"',7"); err != nil {
				return err
			}
			c.Recovered.Add(1)
		}
	}
	return nil
}

// Check fails if money was lost or made, or a transfer has taken place in one bank only, or
// against the decision.
func (c *Coordinator) Check(ctx context.Context) error {
	total := 0
	branches := map[string]int{}
	for _, b := range c.Banks {
		var sum, count, moved int
		if err := b.any().QueryRowContext(ctx, "SELECT (SELECT SUM(v) FROM account), (SELECT COUNT(*) FROM account), (SELECT COALESCE(SUM(amount), 0) FROM ledger)").Scan(&sum, &count, &moved); err != nil {
			return err
		}
		if sum != count*Balance+moved {
			return fmt.Errorf("%s: the accounts have %d, and the ledger says %d", b.Name, sum, count*Balance+moved)
		}
		total += sum - count*Balance
		rows, err := b.any().QueryContext(ctx, "SELECT gtrid FROM ledger")
		if err != nil {
			return err
		}
		for rows.Next() {
			var g string
			if err := rows.Scan(&g); err != nil {
				rows.Close()
				return err
			}
			branches[g]++
		}
		if err := rows.Err(); err != nil {
			return err
		}
	}
	if total != 0 {
		return fmt.Errorf("the banks have %d too much", total)
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	for g, n := range branches {
		if n != 2 || !c.decided[g] {
			return fmt.Errorf("transaction %s has %d branches, decided: %v", g, n, c.decided[g])
		}
	}
	if len(branches) != len(c.decided) {
		return fmt.Errorf("%d transactions were decided, and %d are there", len(c.decided), len(branches))
	}
	return nil
}
