package protocol

import (
	"crypto/ed25519"
	"crypto/rand"
	"encoding/binary"
	"encoding/json"
)

// testDevice 是测试用设备，密钥在运行时随机生成。
type testDevice struct {
	priv ed25519.PrivateKey
	pub  DevicePublic
}

func newDevice() testDevice {
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		panic(err)
	}
	var d testDevice
	d.priv = priv
	copy(d.pub.SignPK[:], pub)
	_, _ = rand.Read(d.pub.KxPK[:])
	return d
}

func (d testDevice) id() Bytes16 { return DeviceID(d.pub.SignPK) }

func sign(priv ed25519.PrivateKey, e *LogEntry) {
	if err := e.decodeAction(); err != nil {
		panic(err)
	}
	copy(e.Sig[:], ed25519.Sign(priv, e.SigningBytes()))
}

func addEntry(acc Bytes16, idx uint64, prev Bytes32, dev DevicePublic, rpk *Bytes32, issuer testDevice) LogEntry {
	raw, _ := json.Marshal(dev)
	e := LogEntry{Account: acc, Index: idx, Prev: prev, Action: "add", Device: raw, RecoveryPK: rpk,
		Issuer: issuer.id(), IssuedAt: 1000 + idx}
	sign(issuer.priv, &e)
	return e
}

func revokeEntry(acc Bytes16, idx uint64, prev Bytes32, target Bytes16, issuer testDevice) LogEntry {
	raw, _ := json.Marshal(target)
	e := LogEntry{Account: acc, Index: idx, Prev: prev, Action: "revoke", Device: raw,
		Issuer: issuer.id(), IssuedAt: 1000 + idx}
	sign(issuer.priv, &e)
	return e
}

func randAccount() Bytes16 {
	var a Bytes16
	_, _ = rand.Read(a[:])
	return a
}

// buildEnvelope 构造一个签名正确的信封；密文部分用随机字节代替（服务器不解密）。
func buildEnvelope(d testDevice, acc Bytes16, epoch uint32, seq uint64, prev Bytes32, kind byte) []byte {
	b := append([]byte("LXE1"), 1, kind)
	b = append(b, acc[:]...)
	id := d.id()
	b = append(b, id[:]...)
	b = binary.BigEndian.AppendUint32(b, epoch)
	b = binary.BigEndian.AppendUint64(b, seq)
	b = append(b, prev[:]...)
	body := make([]byte, 24+256+16)
	_, _ = rand.Read(body)
	b = append(b, body...)
	return append(b, ed25519.Sign(d.priv, b)...)
}
