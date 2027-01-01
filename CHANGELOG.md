# Changelog

Versions are year, month, and the number of the release in that month: `27.1.5` is the fifth release of January 2027.

## Incompatible changes

FunDB is experimental, and what it stores still changes. This list has each change after which older servers and
newer data, or older data and newer servers, do not go together, newest first. See [Upgrades](docs/operations.md#upgrades) for how to change the version.

| Date | Version | Commit | What changed | What to do |
|---|---|---|---|---|
| 2027-01-01 | 27.1.1 | `4ba6088` | New indexes also store texts and [included columns](docs/operations.md#covering-indexes). Older servers do not maintain these copies: after they have changed a row, queries that read only the index can return an old value, without an error. | Replace all servers before you create tables or indexes. If an older server has written to such a table, run `ALTER TABLE ... FORCE`. |
| 2027-01-01 | 27.1.1 | `e0ac208` | [Large values](docs/operations.md#large-values), in rows over 8 kB, are stored apart from their row. Newer servers read older rows; older servers report a corrupt row for newer ones. | Replace all servers at once. Going back needs a backup from before. |
