# What drivers get from the server

Each directory has a program that uses a driver or a framework as applications do and prints all that it gets: values, types, generated
keys, errors, warnings and metadata, with many options of connections. `run.sh` runs it on FunDB and on MySQL and compares the output, so
nothing has to be known about what is right.

```
FUNDB=127.0.0.1:3316 MYSQL=127.0.0.1:3317 test/drivers/run.sh build/drivers-out connectorj
```

The output of both servers and the difference are in `build/drivers-out`. The programs run in containers. Drivers are downloaded with a
checksum and are not part of this repository.

| Directory | Driver |
| --- | --- |
| `connectorj` | MySQL Connector/J |
| `mariadbj` | MariaDB Connector/J |
