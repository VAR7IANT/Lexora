package protocol

import (
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"errors"
)

// 设备日志错误。
var (
	ErrLogEmpty     = errors.New("设备日志为空")
	ErrLogAccount   = errors.New("账户不匹配")
	ErrLogChain     = errors.New("哈希链不连续")
	ErrLogSignature = errors.New("签名验证失败")
	ErrLogIssuer    = errors.New("签发者无效")
	ErrLogAction    = errors.New("日志动作无效")
)

// LogEntry 与 Rust lexora_sync::devicelog::LogEntry 的 JSON 一致。
type LogEntry struct {
	Account    Bytes16         `json:"account"`
	Index      uint64          `json:"index"`
	Prev       Bytes32         `json:"prev"`
	Action     string          `json:"action"`
	Device     json.RawMessage `json:"device,omitempty"`
	RecoveryPK *Bytes32        `json:"recovery_pk,omitempty"`
	Issuer     Bytes16         `json:"issuer"`
	IssuedAt   uint64          `json:"issued_at"`
	Sig        Bytes64         `json:"sig"`

	addDevice *DevicePublic
	revokeID  *Bytes16
}

func (e *LogEntry) decodeAction() error {
	switch e.Action {
	case "add":
		var d DevicePublic
		if err := json.Unmarshal(e.Device, &d); err != nil {
			return ErrLogAction
		}
		e.addDevice = &d
	case "revoke":
		var id Bytes16
		if err := json.Unmarshal(e.Device, &id); err != nil || e.RecoveryPK != nil {
			return ErrLogAction
		}
		e.revokeID = &id
	case "recovery-rotate":
		if e.RecoveryPK == nil || len(e.Device) != 0 {
			return ErrLogAction
		}
	default:
		return ErrLogAction
	}
	return nil
}

// SigningBytes 是规范化签名字节（见 docs/sync-protocol.md §5）。
// 未解码的条目会先解码动作字段；动作无效时返回 nil。
func (e *LogEntry) SigningBytes() []byte {
	if e.addDevice == nil && e.revokeID == nil {
		if e.decodeAction() != nil {
			return nil
		}
	}
	var b bytes.Buffer
	b.WriteString("lexora/device-log/v1\x00")
	b.Write(e.Account[:])
	_ = binary.Write(&b, binary.BigEndian, e.Index)
	b.Write(e.Prev[:])
	switch {
	case e.addDevice != nil:
		b.WriteByte(1)
		b.Write(e.addDevice.SignPK[:])
		b.Write(e.addDevice.KxPK[:])
		var rpk Bytes32
		if e.RecoveryPK != nil {
			rpk = *e.RecoveryPK
		}
		b.Write(rpk[:])
	case e.revokeID != nil:
		b.WriteByte(2)
		b.Write(e.revokeID[:])
	case e.RecoveryPK != nil:
		b.WriteByte(3)
		b.Write(e.RecoveryPK[:])
	default:
		return nil
	}
	b.Write(e.Issuer[:])
	_ = binary.Write(&b, binary.BigEndian, e.IssuedAt)
	return b.Bytes()
}

// Hash = SHA-256(签名字节 ‖ 签名)。
func (e *LogEntry) Hash() Bytes32 {
	h := sha256.New()
	h.Write(e.SigningBytes())
	h.Write(e.Sig[:])
	var out Bytes32
	copy(out[:], h.Sum(nil))
	return out
}

// DeviceLog 是验证后的设备日志状态。
type DeviceLog struct {
	Account    Bytes16
	Entries    []LogEntry
	Active     map[Bytes16]DevicePublic
	everSeen   map[Bytes16]bool
	RecoveryPK Bytes32
}

// RecoveryID 是当前恢复身份的 ID。
func (l *DeviceLog) RecoveryID() Bytes16 { return DeviceID(l.RecoveryPK) }

// Head 返回链头序号与哈希。
func (l *DeviceLog) Head() (uint64, Bytes32) {
	last := &l.Entries[len(l.Entries)-1]
	return last.Index, last.Hash()
}

// VerifyLog 从头验证整条日志。
func VerifyLog(account Bytes16, entries []LogEntry) (*DeviceLog, error) {
	if len(entries) == 0 {
		return nil, ErrLogEmpty
	}
	g := entries[0]
	if err := g.decodeAction(); err != nil {
		return nil, err
	}
	if g.Account != account {
		return nil, ErrLogAccount
	}
	if g.addDevice == nil || g.RecoveryPK == nil || g.Index != 0 || g.Prev != (Bytes32{}) ||
		g.Issuer != DeviceID(g.addDevice.SignPK) {
		return nil, ErrLogAction
	}
	if !Verify(g.addDevice.SignPK, g.SigningBytes(), g.Sig) {
		return nil, ErrLogSignature
	}
	id := DeviceID(g.addDevice.SignPK)
	l := &DeviceLog{
		Account:    account,
		Entries:    []LogEntry{g},
		Active:     map[Bytes16]DevicePublic{id: *g.addDevice},
		everSeen:   map[Bytes16]bool{id: true},
		RecoveryPK: *g.RecoveryPK,
	}
	for _, e := range entries[1:] {
		if err := l.Append(e); err != nil {
			return nil, err
		}
	}
	return l, nil
}

// Append 验证并追加一条条目，失败时状态不变。
func (l *DeviceLog) Append(e LogEntry) error {
	if err := e.decodeAction(); err != nil {
		return err
	}
	if e.Account != l.Account {
		return ErrLogAccount
	}
	idx, h := l.Head()
	if e.Index != idx+1 || e.Prev != h {
		return ErrLogChain
	}
	var pk Bytes32
	if e.Issuer == l.RecoveryID() {
		if e.addDevice == nil || e.RecoveryPK != nil {
			return ErrLogIssuer
		}
		pk = l.RecoveryPK
	} else if d, ok := l.Active[e.Issuer]; ok {
		pk = d.SignPK
	} else {
		return ErrLogIssuer
	}
	if !Verify(pk, e.SigningBytes(), e.Sig) {
		return ErrLogSignature
	}
	switch {
	case e.addDevice != nil:
		id := DeviceID(e.addDevice.SignPK)
		if e.RecoveryPK != nil || l.everSeen[id] || id == l.RecoveryID() {
			return ErrLogAction
		}
		l.Active[id] = *e.addDevice
		l.everSeen[id] = true
	case e.revokeID != nil:
		if _, ok := l.Active[*e.revokeID]; !ok {
			return ErrLogAction
		}
		delete(l.Active, *e.revokeID)
	default:
		l.RecoveryPK = *e.RecoveryPK
	}
	l.Entries = append(l.Entries, e)
	return nil
}
