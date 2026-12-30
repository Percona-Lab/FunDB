package server

import (
	"encoding/json"
	"os"
	"strings"
	"testing"
)

func TestClusterFamilies(t *testing.T) {
	b, err := os.ReadFile("testdata/status.json") // of a small cluster, shortened
	if err != nil {
		t.Fatal(err)
	}
	var d document
	if err := json.Unmarshal(b, &d); err != nil {
		t.Fatal(err)
	}
	show := func(d document) string {
		var out strings.Builder
		for _, f := range clusterFamilies(d) {
			printer{&out}.print(f.name, f.kind, f.help, f.samples...)
		}
		return "\n" + out.String()
	}
	got := show(d)
	for _, line := range []string{
		"database_available 1", `info{redundancy="single",storage_engine="ssd-redwood-1"} 1`, "coordinators_reachable 1", `data_state{state="healthy"} 1`,
		`failures_tolerated{keeping="data"} 0`, `transactions_per_second{result="conflicted"} `, `probe_seconds{step="commit"} 0.00171232`, `limited_by{reason="workload"} 1`,
		`backup_lag_seconds{tag="default"} 12.5`, `process_disk_busy_ratio{process="127.0.0.1:4500",class="log"} `, `log_queue_bytes{process="127.0.0.1:4500",id="99ec2eb62f69e052"} 205`,
		`role{process="127.0.0.1:4500",id="",role="coordinator"} 1`, `storage_read_seconds{process="127.0.0.1:4503",id="684d1a484b111aa2",quantile="0.99"} 0.000325`,
		`start_seconds{process="127.0.0.1:4508",id="f6158248e6a9c7f9",quantile="0.5"} `, "messages 0",
		`commit_seconds{process="`,
	} {
		if !strings.Contains(got, "\n"+line) {
			t.Errorf("no %s", line)
		}
	}
	if n := strings.Count(got, "# TYPE transactions_per_second "); n != 1 {
		t.Errorf("transactions_per_second is described %d times", n)
	}
	if t.Failed() {
		t.Log(got)
	}
	// Without a cluster there is no more than that it is not available.
	for _, d := range []document{nil, {"client": map[string]any{"database_status": map[string]any{"available": false}}}} {
		if got := show(d); strings.Count(got, "\n") != 4 || !strings.Contains(got, "\ndatabase_available 0\n") {
			t.Errorf("without a cluster:%s", got)
		}
	}
}
