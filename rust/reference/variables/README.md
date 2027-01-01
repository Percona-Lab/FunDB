# System variables of the reference servers

`crates/mysql/src/variables/{mysql97,mysql80,mariadb}.txt` list the system variables of MySQL 9.7,
MySQL 8.0 and MariaDB 12.3: names, scopes, types, ranges, defaults and warnings, as the servers
themselves answer. What FunDB does differently is in `fundb.txt` beside them.

To make them again:

1. `probe.py HOST:PORT root 97.json` asks a server of its own, started only for this, about every
   variable: it sets each to some forty values and notes what comes back. Takes a few minutes.
2. Types and ranges that the servers tell, without a line of headings:
   - 9.7: `SELECT variable_name, variable_scope, data_type, min_value, max_value FROM performance_schema.variables_metadata`
   - 8.0: `SELECT variable_name, min_value, max_value FROM performance_schema.variables_info`
   - MariaDB: `SELECT variable_name, variable_scope, variable_type, default_value, numeric_min_value,
     numeric_max_value, numeric_block_size, enum_value_list FROM information_schema.system_variables`
3. `gen.py mysql97 97.json FACTS.tsv MARIADB-FACTS.tsv > ../../crates/mysql/src/variables/mysql97.txt`,
   and likewise for `mysql80` and `mariadb` with the facts of 9.7 as the last argument.

`probe.py` also runs against FunDB, in each mode. The differences that remain are values that depend
on the machine, character sets that FunDB does not have, and checks that belong to other storage engines.

`collations.txt` comes from `information_schema.collations` of MySQL and
`information_schema.collation_character_set_applicability` of MariaDB.
