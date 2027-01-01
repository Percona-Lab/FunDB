# fundb-wire

The server's side of the MySQL protocol. `src/lib.rs` tells how it is used, and `tests/toy` is a small server with it.

```
cargo test -p fundb-wire                             # exchanges byte by byte, and packets that make no sense
ROUNDS=90000 cargo test --release -p fundb-wire --test nonsense

cargo run --release -p fundb-wire --example server -- 127.0.0.1:14400 /tmp/s.sock    # for the clients below
python3 tests/clients/python.py 14400 /tmp/s.sock    # PyMySQL, Connector/Python with and without its C library
cc tests/clients/library.c -lmysqlclient && ./a.out 14400
(cd ../../reference/wire && go run . client 127.0.0.1:14400)                          # go-sql-driver

cargo run --release -p fundb-wire --example load -- 127.0.0.1:14400 PID prepared 16 5  # CPU and memory, see examples/load.rs
```

`tests/recorded` has what MySQL 9.7 and MariaDB 12.3 have answered to the same commands, recorded with `record.py`. The example server answers with the same bytes; with `FLAVOR=mariadb` in its environment it speaks as MariaDB does. It also plays the recorded binary log:

```
mysqlbinlog --read-from-remote-server -h127.0.0.1 -P14400 -uplain binlog.000003
```

`reference/wire serve` is the network part of the Go version by itself, to compare with.
