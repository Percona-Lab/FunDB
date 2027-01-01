// Command wire is the network part of the Go version by itself, to compare fundb-wire with.
//
//	wire passwords        prints the test data for stored passwords
//	wire serve ADDRESS    answers all queries with the same row; user lean, no password
//	wire client ADDRESS   checks the server of crates/wire/examples with go-sql-driver
package main

import (
	"log"
	"os"
)

func main() {
	switch {
	case len(os.Args) == 2 && os.Args[1] == "passwords":
		passwords()
	case len(os.Args) == 3 && os.Args[1] == "serve":
		log.Fatal(serve(os.Args[2]))
	case len(os.Args) == 3 && os.Args[1] == "client":
		if err := try(os.Args[2]); err != nil {
			log.Fatal(err)
		}
	default:
		log.Fatal("usage: wire passwords | wire serve ADDRESS | wire client ADDRESS")
	}
}
