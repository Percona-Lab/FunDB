package sql

import (
	"bytes"
	"crypto/aes"
	"crypto/cipher"
	"crypto/hkdf"
	"crypto/pbkdf2"
	"crypto/sha512"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// blockModes are the values of block_encryption_mode in MySQL's order.
var blockModes = func() (names []string) {
	for _, mode := range []string{"ecb", "cbc", "cfb1", "cfb8", "cfb128", "ofb"} {
		for _, size := range []string{"128", "192", "256"} {
			names = append(names, "aes-"+size+"-"+mode)
		}
	}
	return names
}()

// aesFunction compiles AES_ENCRYPT and AES_DECRYPT (text, key, vector, method
// to derive the key, salt, info or iterations).
func (s *scope) aesFunction(name string, x *ast.FuncCallExpr) (*expr, error) {
	s.volatile = true // the mode decides how many arguments there are
	v, err := s.session.systemVar("block_encryption_mode", false)
	if err != nil {
		return nil, err
	}
	parts := strings.Split(v.String(), "-")
	size, _ := strconv.Atoi(parts[1])
	mode := parts[2]
	if n := len(x.Args); n < 2 || n > 6 || n == 2 && mode != "ecb" {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, name)
	}
	args, err := s.compileAll(x.Args)
	if err != nil {
		return nil, err
	}
	out := typ{kind: store.Bytes, length: max(1, args[0].length*4+16)}
	return applyIn(out, false, args, func(e *env, a []store.Value) (store.Value, error) {
		if a[0].IsNull() || a[1].IsNull() {
			return store.Value{}, nil
		}
		key := foldedKey(a[1].String(), size/8)
		if len(a) > 3 {
			var err error
			if key, err = derivedKey(a[1].String(), a[3:], size/8); err != nil {
				return store.Value{}, err
			}
		}
		var vector []byte
		if mode != "ecb" {
			if vector = []byte(a[2].String()); a[2].IsNull() || len(vector) < aes.BlockSize {
				return store.Value{}, mysql.NewError(1882, "The initialization vector supplied to "+name+" is too short. Must be at least 16 bytes long")
			}
			vector = vector[:aes.BlockSize]
		} else if len(a) == 3 && e.execution != nil {
			e.warn("Warning", mysql.WARN_OPTION_IGNORED, "<IV> option ignored")
		}
		c, err := aes.NewCipher(key)
		if err != nil {
			return store.Value{}, err
		}
		if name == "aes_encrypt" {
			return store.BytesValue(encrypt(c, mode, vector, a[0].String())), nil
		}
		if text, valid := decrypt(c, mode, vector, a[0].String()); valid {
			return store.BytesValue(text), nil
		}
		return store.Value{}, nil
	}), nil
}

// foldedKey makes a key of n bytes from one of any length as MySQL does.
func foldedKey(s string, n int) []byte {
	k := make([]byte, n)
	for i := range len(s) {
		k[i%n] ^= s[i]
	}
	return k
}

func derivedKey(key string, options []store.Value, n int) ([]byte, error) {
	for i, o := range options {
		if limit := 256; o.IsNull() || len(o.String()) >= limit {
			if i == 2 && options[0].String() == "pbkdf2_hmac" {
				limit = 6
			}
			return nil, mysql.NewError(3238, "KDF option size is invalid, please provide valid size < "+itoa(limit)+" bytes and not NULL")
		}
	}
	option := func(i int) string {
		if i < len(options) {
			return options[i].String()
		}
		return ""
	}
	switch option(0) {
	case "hkdf":
		return hkdf.Key(sha512.New, []byte(key), []byte(option(1)), option(2), n)
	case "pbkdf2_hmac":
		rounds := 1000
		if len(options) > 2 {
			if rounds, _ = strconv.Atoi(option(2)); rounds < 1000 || rounds > 65535 {
				return nil, mysql.NewError(3236, "For KDF method pbkdf2_hmac iterations value less than 1000 or more than 65535 is not allowed due to security reasons. "+
					"Please provide iterations >= 1000 and iterations < 65535")
			}
		}
		return pbkdf2.Key(sha512.New, key, []byte(option(1)), rounds, n)
	}
	return nil, mysql.NewError(3235, "KDF method name is not valid. Please use hkdf or pbkdf2_hmac method name")
}

func encrypt(c cipher.Block, mode string, vector []byte, text string) string {
	b := []byte(text)
	if mode == "ecb" || mode == "cbc" {
		n := aes.BlockSize - len(b)%aes.BlockSize
		b = append(b, bytes.Repeat([]byte{byte(n)}, n)...)
	}
	switch mode {
	case "ecb":
		for i := 0; i < len(b); i += aes.BlockSize {
			c.Encrypt(b[i:], b[i:])
		}
	case "cbc":
		cipher.NewCBCEncrypter(c, vector).CryptBlocks(b, b)
	default:
		stream(c, mode, vector, b, false)
	}
	return string(b)
}

func decrypt(c cipher.Block, mode string, vector []byte, text string) (string, bool) {
	b := []byte(text)
	if mode != "ecb" && mode != "cbc" {
		stream(c, mode, vector, b, true)
		return string(b), true
	}
	if len(b) == 0 || len(b)%aes.BlockSize != 0 {
		return "", false
	}
	if mode == "cbc" {
		cipher.NewCBCDecrypter(c, vector).CryptBlocks(b, b)
	} else {
		for i := 0; i < len(b); i += aes.BlockSize {
			c.Decrypt(b[i:], b[i:])
		}
	}
	n := int(b[len(b)-1])
	if n < 1 || n > aes.BlockSize || !bytes.Equal(b[len(b)-n:], bytes.Repeat([]byte{byte(n)}, n)) {
		return "", false
	}
	return string(b[:len(b)-n]), true
}

// stream encrypts or decrypts b in place with a feedback mode, which works on 1,
// 8 or 128 bits at a time.
func stream(c cipher.Block, mode string, vector, b []byte, back bool) {
	register, pad := bytes.Clone(vector), make([]byte, aes.BlockSize)
	switch mode {
	case "ofb", "cfb128":
		for i := range b {
			at := i % aes.BlockSize
			if at == 0 {
				c.Encrypt(pad, register)
			}
			in := b[i]
			b[i] ^= pad[at]
			switch {
			case mode == "ofb":
				register[at] = pad[at]
			case back:
				register[at] = in
			default:
				register[at] = b[i]
			}
		}
	case "cfb8":
		for i, in := range b {
			c.Encrypt(pad, register)
			b[i] ^= pad[0]
			next := b[i]
			if back {
				next = in
			}
			register = append(register[1:], next)
		}
	case "cfb1":
		for i, in := range b {
			var out byte
			for bit := 7; bit >= 0; bit-- {
				c.Encrypt(pad, register)
				from := in >> bit & 1
				to := from ^ pad[0]>>7
				out |= to << bit
				next := to
				if back {
					next = from
				}
				for j := range register {
					register[j] <<= 1
					if j+1 < len(register) {
						register[j] |= register[j+1] >> 7
					} else {
						register[j] |= next
					}
				}
			}
			b[i] = out
		}
	}
}
