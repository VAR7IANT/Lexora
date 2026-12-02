package protocol

import (
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"errors"
)

const (
	headerLen = 106
	tagLen    = 16
	sigLen    = 64
)

// 信封类型。
const (
	KindDelta     = 1
	KindSnapshot  = 2
	KindChainHead = 3
)

// ErrEnvelope 表示信封格式错误或签名无效。
var ErrEnvelope = errors.New("信封无效")

// Header 是信封的明文头。
type Header struct {
	Kind     byte
	Account  Bytes16
	Device   Bytes16
	Epoch    uint32
	Seq      uint64
	PrevHash Bytes32
}

// ParseHeader 只解析格式（魔数、版本、类型、长度），不验证签名。
func ParseHeader(b []byte) (Header, error) {
	var h Header
	if len(b) < headerLen+tagLen+sigLen || !bytes.Equal(b[:4], []byte("LXE1")) || b[4] != 1 {
		return h, ErrEnvelope
	}
	h.Kind = b[5]
	if h.Kind < KindDelta || h.Kind > KindChainHead {
		return h, ErrEnvelope
	}
	copy(h.Account[:], b[6:22])
	copy(h.Device[:], b[22:38])
	h.Epoch = binary.BigEndian.Uint32(b[38:42])
	h.Seq = binary.BigEndian.Uint64(b[42:50])
	copy(h.PrevHash[:], b[50:82])
	if h.Seq == 0 {
		return h, ErrEnvelope
	}
	return h, nil
}

// VerifyEnvelope 用发送设备的签名公钥验证信封签名。
func VerifyEnvelope(b []byte, signPK Bytes32) bool {
	if len(b) < headerLen+tagLen+sigLen {
		return false
	}
	split := len(b) - sigLen
	var sig Bytes64
	copy(sig[:], b[split:])
	return Verify(signPK, b[:split], sig)
}

// EnvelopeHash = SHA-256(完整信封字节)。
func EnvelopeHash(b []byte) Bytes32 {
	return sha256.Sum256(b)
}
