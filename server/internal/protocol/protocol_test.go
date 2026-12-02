package protocol

import (
	"encoding/json"
	"testing"
)

func genesis(t *testing.T) (Bytes16, testDevice, testDevice, *DeviceLog) {
	t.Helper()
	acc := randAccount()
	a := newDevice()
	rec := newDevice()
	rpk := rec.pub.SignPK
	g := addEntry(acc, 0, Bytes32{}, a.pub, &rpk, a)
	l, err := VerifyLog(acc, []LogEntry{g})
	if err != nil {
		t.Fatal(err)
	}
	return acc, a, rec, l
}

func TestLogAddRevokeAndJSONRoundTrip(t *testing.T) {
	acc, a, _, l := genesis(t)
	b := newDevice()
	_, h := l.Head()
	if err := l.Append(addEntry(acc, 1, h, b.pub, nil, a)); err != nil {
		t.Fatal(err)
	}
	_, h = l.Head()
	if err := l.Append(revokeEntry(acc, 2, h, a.id(), b)); err != nil {
		t.Fatal(err)
	}
	if _, ok := l.Active[a.id()]; ok {
		t.Fatal("被撤销设备仍有效")
	}
	raw, _ := json.Marshal(l.Entries)
	var back []LogEntry
	if err := json.Unmarshal(raw, &back); err != nil {
		t.Fatal(err)
	}
	l2, err := VerifyLog(acc, back)
	if err != nil {
		t.Fatal(err)
	}
	_, h1 := l.Head()
	_, h2 := l2.Head()
	if h1 != h2 {
		t.Fatal("链头不一致")
	}
	// 被撤销设备不能签发，也不能被重新添加。
	_, h = l.Head()
	if err := l.Append(addEntry(acc, 3, h, newDevice().pub, nil, a)); err != ErrLogIssuer {
		t.Fatalf("want issuer error, got %v", err)
	}
	if err := l.Append(addEntry(acc, 3, h, a.pub, nil, b)); err != ErrLogAction {
		t.Fatalf("want action error, got %v", err)
	}
}

func TestLogRejectsForgeryAndBrokenChain(t *testing.T) {
	acc, a, _, l := genesis(t)
	b := newDevice()
	_, h := l.Head()
	e := addEntry(acc, 1, h, b.pub, nil, a)
	forged := e
	var d DevicePublic
	_ = json.Unmarshal(e.Device, &d)
	d.KxPK[0] ^= 1
	forged.Device, _ = json.Marshal(d)
	if err := l.Append(forged); err != ErrLogSignature {
		t.Fatalf("want signature error, got %v", err)
	}
	bad := addEntry(acc, 2, h, b.pub, nil, a)
	if err := l.Append(bad); err != ErrLogChain {
		t.Fatalf("want chain error, got %v", err)
	}
	if _, err := VerifyLog(randAccount(), l.Entries); err != ErrLogAccount {
		t.Fatalf("want account error, got %v", err)
	}
}

func TestRecoveryIdentityOnlyAdds(t *testing.T) {
	acc, a, rec, l := genesis(t)
	_, h := l.Head()
	n := newDevice()
	if err := l.Append(addEntry(acc, 1, h, n.pub, nil, rec)); err != nil {
		t.Fatal(err)
	}
	_, h = l.Head()
	if err := l.Append(revokeEntry(acc, 2, h, a.id(), rec)); err != ErrLogIssuer {
		t.Fatalf("want issuer error, got %v", err)
	}
}

func TestEnvelopeHeaderAndSignature(t *testing.T) {
	a := newDevice()
	acc := randAccount()
	env := buildEnvelope(a, acc, 2, 7, Bytes32{1}, KindDelta)
	h, err := ParseHeader(env)
	if err != nil || h.Account != acc || h.Device != a.id() || h.Epoch != 2 || h.Seq != 7 || h.PrevHash != (Bytes32{1}) {
		t.Fatalf("header %+v err %v", h, err)
	}
	if !VerifyEnvelope(env, a.pub.SignPK) {
		t.Fatal("签名应有效")
	}
	if VerifyEnvelope(env, newDevice().pub.SignPK) {
		t.Fatal("其他设备公钥不应通过")
	}
	env[100] ^= 1
	if VerifyEnvelope(env, a.pub.SignPK) {
		t.Fatal("篡改后不应通过")
	}
	if _, err := ParseHeader(env[:60]); err == nil {
		t.Fatal("过短应失败")
	}
	zero := buildEnvelope(a, acc, 0, 0, Bytes32{}, KindDelta)
	if _, err := ParseHeader(zero); err == nil {
		t.Fatal("seq=0 应失败")
	}
}

func TestHexRejectsUppercaseAndWrongLength(t *testing.T) {
	var b Bytes16
	if err := json.Unmarshal([]byte(`"ABCDEF00000000000000000000000000"`), &b); err == nil {
		t.Fatal("大写应被拒绝")
	}
	if err := json.Unmarshal([]byte(`"00"`), &b); err == nil {
		t.Fatal("长度错误应被拒绝")
	}
}
