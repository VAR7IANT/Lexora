// Package protocol 实现服务器端需要的 LXS v1 结构校验：信封头解析与签名验证、
// 设备日志哈希链与签名验证。服务器从不解密任何内容。
package protocol

import (
	"encoding/hex"
	"encoding/json"
	"errors"
)

// Bytes16 / Bytes32 / Bytes64 在 JSON 中编码为小写十六进制字符串，与 Rust 端一致。
type (
	Bytes16 [16]byte
	Bytes32 [32]byte
	Bytes64 [64]byte
)

var errHex = errors.New("十六进制格式错误")

func decodeFixed(data []byte, out []byte) error {
	var s string
	if err := json.Unmarshal(data, &s); err != nil {
		return err
	}
	if len(s) != len(out)*2 {
		return errHex
	}
	for _, c := range s {
		if c >= 'A' && c <= 'F' {
			return errHex
		}
	}
	_, err := hex.Decode(out, []byte(s))
	return err
}

func (b Bytes16) MarshalJSON() ([]byte, error) { return json.Marshal(hex.EncodeToString(b[:])) }
func (b Bytes32) MarshalJSON() ([]byte, error) { return json.Marshal(hex.EncodeToString(b[:])) }
func (b Bytes64) MarshalJSON() ([]byte, error) { return json.Marshal(hex.EncodeToString(b[:])) }

func (b *Bytes16) UnmarshalJSON(d []byte) error { return decodeFixed(d, b[:]) }
func (b *Bytes32) UnmarshalJSON(d []byte) error { return decodeFixed(d, b[:]) }
func (b *Bytes64) UnmarshalJSON(d []byte) error { return decodeFixed(d, b[:]) }

func (b Bytes16) String() string { return hex.EncodeToString(b[:]) }

// UnmarshalText 解析 URL 路径等处的小写十六进制 ID。
func (b *Bytes16) UnmarshalText(s []byte) error {
	q, _ := json.Marshal(string(s))
	return decodeFixed(q, b[:])
}
