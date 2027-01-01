# How queries run

`engine` runs plans. It knows no SQL text, no names and no dialect. A front end (`mysql` now, PostgreSQL later) parses, resolves names
and types, and makes the plan. What differs between dialects, such as how a text becomes a number, is in the functions that the front
end puts into the plan.

## Chunks

Rows move in chunks: rows of `store::Value`, each with a place for every *register* of the plan. The values of a row are next to each
other, since most statements read few rows and use most of their values. A chunk owns what its values borrow: the
answers of FoundationDB, and an arena for what was computed. So texts are not copied between FoundationDB and the client unless
something has to keep them.

* A chunk has as many rows as an answer of FoundationDB has, up to a limit. For a point select that is one.
* A *selection* lists the rows that count. Filters make it shorter and move nothing.
* The borrowing is done with the `self_cell` crate. There is no `unsafe` in `engine`.
* Chunks are used again within a session and by its next statement. One that has become large is given back.

## Expressions

An expression is a list of operations, a *program*, which is run for a whole chunk: each operation reads registers and fills one, for the
rows of the selection. The kind of an operation is looked at once for each chunk, not for each row.

* Common operations have loops of their own (*kernels*) for the types they often have. A kernel may leave any row to the function, so it
  cannot change a result. There are kernels for comparing and adding integers, decimals and times, comparing
  texts in a collation, `LIKE`, `IN` with constants, `AND`, `OR`, `NOT`, `IS NULL`.
* All others call a function for each row, `fn(&mut Context, &[Value]) -> Result<Value>`. Most functions of MySQL stay this simple.
* `AND`, `OR`, `CASE`, `IF` and `COALESCE` evaluate the later operands only for the rows that need them. Errors and warnings are the same as
  when evaluating row by row: a chunk keeps the first error with its row, and it counts only if that row is reached.
* Expressions never wait. What has to read (subqueries, stored functions, `NEXTVAL`) is taken out of the expression by the front end and
  becomes an `Apply` step that fills a register before it. What is the same for all rows is computed once before the plan runs.

## Steps

A plan is a tree of steps. Each has `async fn next(&mut self) -> Result<Option<Chunk>>`. There is one dynamic call and one allocation at most for
each step and chunk, and none for each row.

* **Sources:** point reads (many at once), ranges of rows and of index entries, unions of ranges, values, results of front end code
  (`information_schema`).
* **Joins:** lookups for a whole chunk at once, hash joins, and nested loops when there is no equality.
* **Apply:** correlated subqueries for a chunk at once. Equal outer values run once.
* **Others:** group (hash or ordered), sort, first N, distinct, append, limit, windows, and recursion (`recursive.rs`: each round reads the rows of the one before).
* **Filters and computed values** are no steps. Each step that makes rows has a list of them (a *pipe*) for its chunks.
* **Locks and changes** are steps too, so that `UPDATE`, `DELETE` and `INSERT … SELECT` are plans like others.

## Parallel work

*This is not built yet.* The store has to offer two things for it: keys that divide a range, and a second reader at the version of a
transaction. With one storage server it would gain nothing: one task reads as many rows in a second as that server delivers.

A plan whose rows can be computed in any order is divided into ranges of keys. Workers of the runtime take one range after the other, each
with its own copy of the steps below the point where rows come together. How many work at once follows from how busy the processor is
and whether more workers make it faster, which is measured while the query runs.

## Plans are shared

A plan never changes while it runs. What a run needs is apart from it. So all sessions use the same plan for the same statement. The cache is
limited in bytes. Literals are taken out of the text of a statement first, and the values on which the choice of a plan depends are
part of its key. A plan names the definitions that it was made with, and is made again only if one of them has changed.

## Memory

Each statement has an account for memory, with that of the session and of the server above it. Chunks, hash tables, sorts and kept results
take from it before they grow. A statement that would go above a limit fails with an error. Results are sent while they are computed, and
a slow client makes the steps wait.

## Stopping

`KILL`, a limit of time and a client that has gone are looked at once for each chunk, and end every wait.

## Fairness

Long queries do not slow down short ones: the work of a statement is done in short turns of one chunk, and others run between them. That a
statement that has used much processor time gets its next turn after those that have used little is not built yet.

## Ideas of others

pgrust rewrites PostgreSQL in Rust. Its license is AGPL, so its code is neither copied nor read for this. What its public articles describe
was weighed for FunDB:

| Idea | Here |
|---|---|
| In `GROUP BY`, look into the hash table only when the key differs from that of the row before | To try. Costs one comparison, and keys of FoundationDB arrive in order |
| Short queries before long ones | Turns of one chunk so far, see above |
| One limit for all memory; the statement with the most is ended when it is reached | Taken: accounts for statement, session and server |
| Statistics on the parts of JSON documents | To try with PostgreSQL's `jsonb` |
| Thousands of statements of drivers and applications that nobody looks at while fixing | Taken: a part of the test statements is set apart and only counted |
| One definition of each interface that several people or agents build on | Taken. Theirs was written twice and differed in thousands of places |
| Machine code for each query | Not now. Loops for whole chunks get most of the gain, and reading from FoundationDB takes more time than computing. Measured again after the first version |
| Correcting estimates with what earlier runs have seen | Not by itself. It made one of their queries 10 times slower. A plan may change while it runs instead |
| Own columnar storage, sums of floats in another order | No. The first is another product, the second changes results |
