# The Go side of `crates/parser`

The crate is made from TiDB's parser, in the version that `go.mod` names (the same as in FunDB's `go.mod`).

## `gen`: the generator

It builds the LALR tables with goyacc and translates the actions, the types of the syntax tree and the functions that write
statements to Rust. `gen/overrides.rs` has the parts that are written by hand; each begins with the rule or function that it
replaces. What it can't translate it prints as `BAD`, and there should be none.

```
cd rust/reference/parser
go run ./gen                        # writes to out/
cp out/dump_nodes.rs ../../crates/parser/tests/dump/nodes.rs
rm out/dump_nodes.rs
mv out/*.rs ../../crates/parser/src/
cd ../.. && cargo fmt -p fundb-parser
```

`gen/changes.go` has what MySQL knows and TiDB's grammar does not. The generator applies it to a copy of TiDB's parser in
`work/`, where goyacc makes new tables; it stops if the grammar has conflicts.

For a new version of TiDB's parser: change `go.mod`, run this, build, and make the checksums again.

## `dump`: what the Go parser makes of statements

`dump < statements` prints for each statement the syntax tree, warnings, the error, the statement written in two ways, and
its normal forms with the digest. `cargo run --release --example dump` prints the same with the Rust parser, so `diff` shows
what is different. Statements are separated by a line `-- >8 --`. Both know `-mode`, `-maria`, `-more`, `-nowindow`,
`-lax` and `-sums`.

`dump -extract directory` collects statements from Go tests and scripts. `testdata/tidb.sql` is from the tests of TiDB's
parser, `testdata/fundb.sql` from FunDB's `internal` and `test`. MySQL's own tests are GPL: compare with them, but do not
add them here.

```
go build -modfile work.mod -o godump ./dump   # after gen, with the same changes
T=../../crates/parser/testdata
M=ANSI_QUOTES,PIPES_AS_CONCAT,NO_BACKSLASH_ESCAPES,IGNORE_SPACE,HIGH_NOT_PRECEDENCE,REAL_AS_FLOAT
for c in tidb fundb; do
  ./godump -sums                    < $T/$c.sql > $T/$c.default.sums
  ./godump -sums -mode $M           < $T/$c.sql > $T/$c.ansi.sums
  ./godump -sums -maria -more -lax  < $T/$c.sql > $T/$c.maria.sums
  ./godump -sums -nowindow -maria   < $T/$c.sql > $T/$c.nowindow.sums
done
```

`dump -memory bench` and `dump -memory 64` measure time and memory like `cargo bench -p fundb-parser` and
`cargo bench -p fundb-parser -- 64`.

## Where the results differ

`tests/agree.rs` allows only the first two.

- TABLESAMPLE and REPEATABLE with something that is not a number: Go makes a literal without a value, which can't be written
  again. Rust keeps the expression.
- The position in the text of `{d '..'}` and `{fn ..}`, of NOT EXISTS and of the value of DEFAULT: in Go a later rule without
  symbols moves it by accident. The two programs leave out the last two. FunDB does not use positions of expressions.
- Decimal numbers with more than 81 digits: TiDB's test driver, which FunDB uses, panics. Rust reads them.
- Errors of `restore` have only the innermost text.
- Hints may be nested 200 levels deep, in Go 10000.
