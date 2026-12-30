package store

import "github.com/Percona-Lab/FunDB/internal/fdb"

// ClusterStatus returns FoundationDB's status of itself, the JSON document that
// "status json" of fdbcli shows. It has something to say even if the cluster does not work.
func (d *DB) ClusterStatus() ([]byte, error) {
	tr, err := d.handles[0].CreateTransaction()
	if err != nil {
		return nil, err
	}
	defer tr.Cancel()
	return tr.Get(fdb.Key("\xff\xff/status/json")).Get()
}
