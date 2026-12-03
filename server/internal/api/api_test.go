package api

import (
	"context"
	"net/http"
	"testing"
	"time"

	"github.com/VAR7IANT/lexora/server/internal/protocol"
)

// world 创建账户：首台设备 A 与恢复身份 R。
type world struct {
	*env
	acc  protocol.Bytes16
	a, r *dev
	head protocol.Bytes32
	idx  uint64
}

func newWorld(t *testing.T) *world {
	e := newEnv(t)
	w := &world{env: e, a: newDev(), r: newDev()}
	copy(w.acc[:], rnd(16))
	code, h, _ := NewInviteCode()
	_ = e.st.CreateInvite(context.Background(), h, 0, e.now.Add(time.Hour).Unix())
	rpk := w.r.pub.SignPK
	g := entry(w.acc, 0, protocol.Bytes32{}, "add", w.a.pub, &rpk, w.a.id(), w.a.priv)
	req := createAccountReq{Invite: code, Genesis: g, Keys: map[string]B64{
		"recovery": rnd(72), w.a.id().String(): rnd(72),
	}}
	if c := e.do("POST", "/v1/accounts", "", req, nil); c != http.StatusCreated {
		t.Fatalf("创建账户 %d", c)
	}
	if c := e.do("POST", "/v1/accounts", "", req, nil); c != http.StatusGone {
		t.Fatalf("邀请码复用应失败 %d", c)
	}
	w.head = g.Hash()
	var code2 int
	w.a.tok, code2 = e.login(w.acc, w.a.id(), w.a.priv)
	if code2 != http.StatusOK {
		t.Fatalf("登录 %d", code2)
	}
	return w
}

func (w *world) appendEntry(tok string, action string, device any, issuer *dev) int {
	e := entry(w.acc, w.idx+1, w.head, action, device, nil, issuer.id(), issuer.priv)
	c := w.do("POST", "/v1/device-log", tok, map[string]any{"entry": e}, nil)
	if c == http.StatusOK {
		w.idx++
		w.head = e.Hash()
	}
	return c
}

func TestAuthRejectsWrongSignatureAndReplay(t *testing.T) {
	w := newWorld(t)
	var ch struct{ Challenge B64 }
	w.do("POST", "/v1/auth/challenge", "", idPair{w.acc, w.a.id()}, &ch)
	other := newDev()
	var c [32]byte
	copy(c[:], ch.Challenge)
	bad := tokenReq{idPair{w.acc, w.a.id()}, ch.Challenge, B64(signWith(other, c))}
	if code := w.do("POST", "/v1/auth/token", "", bad, nil); code != http.StatusUnauthorized {
		t.Fatalf("错误签名 %d", code)
	}
	good := tokenReq{idPair{w.acc, w.a.id()}, ch.Challenge, B64(signWith(w.a, c))}
	if code := w.do("POST", "/v1/auth/token", "", good, nil); code != http.StatusUnauthorized {
		t.Fatalf("挑战已被消耗，重放应失败 %d", code)
	}
	if code := w.do("GET", "/v1/device-log", "", nil, nil); code != http.StatusUnauthorized {
		t.Fatal("无令牌应拒绝")
	}
	w.now = w.now.Add(2 * time.Hour)
	if code := w.do("GET", "/v1/device-log", w.a.tok, nil, nil); code != http.StatusUnauthorized {
		t.Fatal("过期令牌应拒绝")
	}
}

func signWith(d *dev, c [32]byte) []byte {
	return edSign(d, protocol.ChallengeMessage(origin, c))
}

func TestEnvelopesSequenceAndSnapshot(t *testing.T) {
	w := newWorld(t)
	e1 := w.a.envelope(w.acc, protocol.KindDelta)
	e2 := w.a.envelope(w.acc, protocol.KindSnapshot)
	var res struct{ Results []envResult }
	if c := w.do("POST", "/v1/envelopes", w.a.tok, map[string]any{"envelopes": []B64{e1, e2}}, &res); c != http.StatusOK {
		t.Fatalf("上传 %d %+v", c, res)
	}
	w.do("POST", "/v1/envelopes", w.a.tok, map[string]any{"envelopes": []B64{e1}}, &res)
	if res.Results[0].Status != "duplicate" {
		t.Fatal("重复上传应幂等")
	}
	saved := *w.a
	e3 := w.a.envelope(w.acc, protocol.KindDelta)
	*w.a = saved
	alt := w.a.envelope(w.acc, protocol.KindDelta)
	w.do("POST", "/v1/envelopes", w.a.tok, map[string]any{"envelopes": []B64{e3}}, nil)
	if c := w.do("POST", "/v1/envelopes", w.a.tok, map[string]any{"envelopes": []B64{alt}}, nil); c != http.StatusConflict {
		t.Fatalf("同序号不同内容应 409，得到 %d", c)
	}
	forged := w.a.envelope(w.acc, protocol.KindDelta)
	forged[100] ^= 1
	if c := w.do("POST", "/v1/envelopes", w.a.tok, map[string]any{"envelopes": []B64{forged}}, nil); c != http.StatusBadRequest {
		t.Fatalf("篡改信封应拒绝 %d", c)
	}
	var list struct {
		Envelopes []storedJSON
		Next      int64
	}
	w.do("GET", "/v1/envelopes?after=0&limit=2", w.a.tok, nil, &list)
	if len(list.Envelopes) != 2 {
		t.Fatalf("拉取 %d", len(list.Envelopes))
	}
	w.do("GET", "/v1/envelopes?after="+itoa(list.Next), w.a.tok, nil, &list)
	if len(list.Envelopes) != 1 {
		t.Fatalf("增量拉取 %d", len(list.Envelopes))
	}
	var snap storedJSON
	if c := w.do("GET", "/v1/snapshots/latest", w.a.tok, nil, &snap); c != http.StatusOK || string(snap.Data) != string(e2) {
		t.Fatal("最新快照错误")
	}
}

func TestQRPairingRevokeAndKeys(t *testing.T) {
	w := newWorld(t)
	var p struct {
		PairingID protocol.Bytes16 `json:"pairing_id"`
	}
	if c := w.do("POST", "/v1/pairing", w.a.tok, map[string]string{"mode": "qr"}, &p); c != http.StatusCreated {
		t.Fatalf("创建配对 %d", c)
	}
	b := newDev()
	join := joinReq{PairingID: &p.PairingID, Device: &b.pub, MAC: rnd(32)}
	if c := w.do("POST", "/v1/pairing/join", "", join, nil); c != http.StatusOK {
		t.Fatalf("加入 %d", c)
	}
	if c := w.do("POST", "/v1/pairing/join", "", join, nil); c != http.StatusConflict {
		t.Fatalf("重复加入应拒绝 %d", c)
	}
	path := "/v1/pairing/" + p.PairingID.String()
	if c := w.do("POST", path+"/approve", w.a.tok, nil, nil); c != http.StatusConflict {
		t.Fatalf("未写日志前不能批准 %d", c)
	}
	if c := w.appendEntry(w.a.tok, "add", b.pub, w.a); c != http.StatusOK {
		t.Fatalf("追加日志 %d", c)
	}
	if c := w.do("PUT", "/v1/keys/0", w.a.tok, map[string]any{"keys": map[string]B64{b.id().String(): rnd(72)}}, nil); c != http.StatusNoContent {
		t.Fatalf("上传封装密钥 %d", c)
	}
	if c := w.do("PUT", "/v1/keys/0", w.a.tok, map[string]any{"keys": map[string]B64{newDev().id().String(): rnd(72)}}, nil); c != http.StatusBadRequest {
		t.Fatalf("未知接收者应拒绝 %d", c)
	}
	if c := w.do("POST", path+"/approve", w.a.tok, nil, nil); c != http.StatusOK {
		t.Fatalf("批准 %d", c)
	}
	b.tok, _ = w.login(w.acc, b.id(), b.priv)
	if c := w.do("GET", "/v1/keys/0", b.tok, nil, nil); c != http.StatusOK {
		t.Fatalf("新设备取密钥 %d", c)
	}
	if c := w.do("GET", "/v1/keys/0?recipient=recovery", b.tok, nil, nil); c != http.StatusForbidden {
		t.Fatalf("设备不应读取恢复封装 %d", c)
	}
	// A 撤销 B：B 的令牌立即失效，且不能再认证。
	if c := w.appendEntry(w.a.tok, "revoke", b.id(), w.a); c != http.StatusOK {
		t.Fatalf("撤销 %d", c)
	}
	if c := w.do("GET", "/v1/device-log", b.tok, nil, nil); c != http.StatusUnauthorized {
		t.Fatalf("被撤销设备令牌应失效 %d", c)
	}
	if _, c := w.login(w.acc, b.id(), b.priv); c != http.StatusUnauthorized {
		t.Fatalf("被撤销设备不能认证 %d", c)
	}
}

func TestRecoveryTokenIsRestrictedAndSingleUse(t *testing.T) {
	w := newWorld(t)
	tok, c := w.login(w.acc, w.r.id(), w.r.priv)
	if c != http.StatusOK {
		t.Fatalf("恢复认证 %d", c)
	}
	if c := w.do("GET", "/v1/keys/0?recipient=recovery", tok, nil, nil); c != http.StatusOK {
		t.Fatalf("恢复令牌读取恢复封装 %d", c)
	}
	if c := w.do("GET", "/v1/envelopes", tok, nil, nil); c != http.StatusForbidden {
		t.Fatalf("恢复令牌不能拉取信封 %d", c)
	}
	if c := w.appendEntry(tok, "revoke", w.a.id(), w.r); c != http.StatusBadRequest {
		t.Fatalf("恢复身份不能撤销设备 %d", c)
	}
	n := newDev()
	if c := w.appendEntry(tok, "add", n.pub, w.r); c != http.StatusOK {
		t.Fatalf("恢复身份添加设备 %d", c)
	}
	if c := w.do("GET", "/v1/device-log", tok, nil, nil); c != http.StatusUnauthorized {
		t.Fatalf("恢复令牌用后应作废 %d", c)
	}
	if c := w.appendEntry(w.a.tok, "add", newDev().pub, n); c != http.StatusForbidden {
		t.Fatalf("签发者必须是令牌所属设备 %d", c)
	}
}

func TestSASPairingOrderAndCommitment(t *testing.T) {
	w := newWorld(t)
	var p struct {
		PairingID protocol.Bytes16 `json:"pairing_id"`
		Code      string           `json:"code"`
	}
	w.do("POST", "/v1/pairing", w.a.tok, map[string]string{"mode": "sas"}, &p)
	if len(p.Code) != 8 {
		t.Fatalf("配对码 %q", p.Code)
	}
	var found struct {
		PairingID protocol.Bytes16 `json:"pairing_id"`
	}
	if c := w.do("POST", "/v1/pairing/join", "", joinReq{Code: p.Code}, &found); c != http.StatusOK || found.PairingID != p.PairingID {
		t.Fatalf("按配对码查找 %d", c)
	}
	path := "/v1/pairing/" + p.PairingID.String()
	b := newDev()
	nb := rnd(32)
	reveal := func(tok string, d *dev, n []byte, head *protocol.Bytes32) int {
		return w.do("POST", path+"/reveal", tok, map[string]any{"device": d.pub, "nonce": B64(n), "head": head}, nil)
	}
	if c := reveal(w.a.tok, w.a, rnd(32), &w.head); c != http.StatusConflict {
		t.Fatalf("B 未承诺前 A 不能公开 %d", c)
	}
	commit := sha([]byte("lexora/pair-commit/v1"), b.pub.SignPK[:], b.pub.KxPK[:], nb)
	if c := w.do("POST", path+"/commit", "", map[string]any{"commit": B64(commit)}, nil); c != http.StatusOK {
		t.Fatalf("承诺 %d", c)
	}
	if c := reveal("", b, nb, nil); c != http.StatusForbidden {
		t.Fatalf("A 公开前 B 不能公开 %d", c)
	}
	if c := reveal(w.a.tok, w.a, rnd(32), &w.head); c != http.StatusOK {
		t.Fatalf("A 公开 %d", c)
	}
	if c := reveal("", b, rnd(32), nil); c != http.StatusBadRequest {
		t.Fatalf("承诺不符应拒绝 %d", c)
	}
	if c := reveal("", b, nb, nil); c != http.StatusOK {
		t.Fatalf("B 公开 %d", c)
	}
	if c := w.do("POST", "/v1/pairing/join", "", joinReq{Code: p.Code}, nil); c != http.StatusConflict {
		t.Fatalf("配对码只能使用一次 %d", c)
	}
	w.appendEntry(w.a.tok, "add", b.pub, w.a)
	if c := w.do("POST", path+"/approve", w.a.tok, nil, nil); c != http.StatusOK {
		t.Fatalf("批准 %d", c)
	}
}

func TestJoinIsRateLimited(t *testing.T) {
	w := newWorld(t)
	last := 0
	for i := 0; i < 6; i++ {
		last = w.do("POST", "/v1/pairing/join", "", joinReq{Code: "00000000"}, nil)
	}
	if last != http.StatusTooManyRequests {
		t.Fatalf("第 6 次应限速 %d", last)
	}
}

func TestHeadsReportsDeviceSeqLogIndexAndEpoch(t *testing.T) {
	w := newWorld(t)
	var h struct {
		Devices  map[string]uint64 `json:"devices"`
		LogIndex uint64            `json:"log_index"`
		Epoch    *uint32           `json:"epoch"`
	}
	if c := w.do("GET", "/v1/heads", w.a.tok, nil, &h); c != http.StatusOK {
		t.Fatalf("heads %d", c)
	}
	if len(h.Devices) != 0 || h.LogIndex != 0 || h.Epoch == nil || *h.Epoch != 0 {
		t.Fatalf("新账户 heads 错误 %+v", h)
	}
	envs := []B64{w.a.envelope(w.acc, protocol.KindDelta), w.a.envelope(w.acc, protocol.KindDelta)}
	w.do("POST", "/v1/envelopes", w.a.tok, map[string]any{"envelopes": envs}, nil)
	if c := w.do("PUT", "/v1/keys/3", w.a.tok, map[string]any{"keys": map[string]B64{"recovery": rnd(72)}}, nil); c != http.StatusNoContent {
		t.Fatalf("上传纪元密钥 %d", c)
	}
	b := newDev()
	if c := w.appendEntry(w.a.tok, "add", b.pub, w.a); c != http.StatusOK {
		t.Fatalf("追加日志 %d", c)
	}
	w.do("GET", "/v1/heads", w.a.tok, nil, &h)
	if h.Devices[w.a.id().String()] != 2 || h.LogIndex != 1 || *h.Epoch != 3 {
		t.Fatalf("heads 错误 %+v", h)
	}
	if c := w.do("GET", "/v1/heads", "", nil, nil); c != http.StatusUnauthorized {
		t.Fatalf("无令牌应拒绝 %d", c)
	}
	// 恢复令牌可读取元数据。
	rtok, _ := w.login(w.acc, w.r.id(), w.r.priv)
	if c := w.do("GET", "/v1/heads", rtok, nil, &h); c != http.StatusOK {
		t.Fatalf("恢复令牌读取 heads %d", c)
	}
}
