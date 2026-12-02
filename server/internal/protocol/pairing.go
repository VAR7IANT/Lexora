package protocol

import (
	"crypto/sha256"
	"crypto/subtle"
)

// CheckPairCommit 核对 SAS 承诺：C_B = SHA-256("lexora/pair-commit/v1" ‖ sign_pk_B ‖ kx_pk_B ‖ n_B)。
func CheckPairCommit(commit []byte, b DevicePublic, nonce []byte) bool {
	h := sha256.New()
	h.Write([]byte("lexora/pair-commit/v1"))
	h.Write(b.SignPK[:])
	h.Write(b.KxPK[:])
	h.Write(nonce)
	return len(commit) == 32 && subtle.ConstantTimeCompare(commit, h.Sum(nil)) == 1
}
