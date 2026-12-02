package protocol

import (
	"crypto/ed25519"
	"crypto/sha256"
)

// DeviceID = SHA-256("lexora/device-id/v1" ‖ sign_pk) 前 16 字节。
func DeviceID(signPK Bytes32) Bytes16 {
	h := sha256.New()
	h.Write([]byte("lexora/device-id/v1"))
	h.Write(signPK[:])
	var id Bytes16
	copy(id[:], h.Sum(nil)[:16])
	return id
}

// DevicePublic 是设备的公开身份。
type DevicePublic struct {
	SignPK Bytes32 `json:"sign_pk"`
	KxPK   Bytes32 `json:"kx_pk"`
}

// Verify 验证 Ed25519 签名。
func Verify(pk Bytes32, msg []byte, sig Bytes64) bool {
	return ed25519.Verify(ed25519.PublicKey(pk[:]), msg, sig[:])
}

// ChallengeMessage 是认证挑战的签名消息："lexora/auth/v1" ‖ 0 ‖ origin ‖ 0 ‖ challenge。
func ChallengeMessage(origin string, challenge [32]byte) []byte {
	m := append([]byte("lexora/auth/v1\x00"), origin...)
	m = append(m, 0)
	return append(m, challenge[:]...)
}
