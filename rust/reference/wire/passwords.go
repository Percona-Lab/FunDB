package main

import (
	"fmt"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/auth"
)

// passwords prints plugins, passwords and what FunDB stores for them, the last two in
// hexadecimal digits.
func passwords() {
	for _, p := range []string{"x", "secret", "Grüße, 世界", strings.Repeat("0123456789", 7), strings.Repeat("z", 256)} {
		fmt.Printf("%s %x %x\n", mysql.AUTH_CACHING_SHA2_PASSWORD, p, auth.NewHashPassword(p, mysql.AUTH_CACHING_SHA2_PASSWORD))
		fmt.Printf("%s %x %x\n", mysql.AUTH_NATIVE_PASSWORD, p, mysql.EncodePasswordHex(mysql.NativePasswordHash([]byte(p))))
	}
}
