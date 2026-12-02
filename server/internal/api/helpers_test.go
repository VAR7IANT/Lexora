package api

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strconv"
	"testing"
	"time"

	"github.com/VAR7IANT/lexora/server/internal/protocol"
	"github.com/VAR7IANT/lexora/server/internal/store"
)

const origin = "https://sync.test.invalid"

// 所有密钥与数据均在运行时随机生成。
type dev struct {
	priv ed25519.PrivateKey
	pub  protocol.DevicePublic
	tok  string
	seq  uint64
	prev protocol.Bytes32
}

func newDev() *dev {
	pub, priv, _ := ed25519.GenerateKey(rand.Reader)
	d := &dev{priv: priv}
	copy(d.pub.SignPK[:], pub)
	_, _ = rand.Read(d.pub.KxPK[:])
	return d
}

func (d *dev) id() protocol.Bytes16 { return protocol.DeviceID(d.pub.SignPK) }

type env struct {
	t   *testing.T
	ts  *httptest.Server
	st  *store.Store
	srv *Server
	now time.Time
}

func newEnv(t *testing.T) *env {
	t.Helper()
	st, err := store.Open(context.Background(), filepath.Join(t.TempDir(), "s.db"))
	if err != nil {
		t.Fatal(err)
	}
	e := &env{t: t, st: st, now: time.Unix(1_800_000_000, 0)}
	e.srv = New(st, Config{Origin: origin, Now: func() time.Time { return e.now }},
		slog.New(slog.NewTextHandler(io.Discard, nil)))
	e.ts = httptest.NewServer(e.srv.Handler())
	t.Cleanup(func() { e.ts.Close(); st.Close() })
	return e
}

func (e *env) do(method, path, tok string, body any, out any) int {
	e.t.Helper()
	var rd io.Reader
	if body != nil {
		b, _ := json.Marshal(body)
		rd = bytes.NewReader(b)
	}
	req, _ := http.NewRequest(method, e.ts.URL+path, rd)
	if tok != "" {
		req.Header.Set("Authorization", "Bearer "+tok)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		e.t.Fatal(err)
	}
	defer resp.Body.Close()
	if out != nil {
		_ = json.NewDecoder(resp.Body).Decode(out)
	}
	return resp.StatusCode
}

func signEntry(priv ed25519.PrivateKey, e *protocol.LogEntry) {
	copy(e.Sig[:], ed25519.Sign(priv, e.SigningBytes()))
}

func entry(acc protocol.Bytes16, idx uint64, prev protocol.Bytes32, action string, device any,
	rpk *protocol.Bytes32, issuer protocol.Bytes16, priv ed25519.PrivateKey) protocol.LogEntry {
	raw, _ := json.Marshal(device)
	if device == nil {
		raw = nil
	}
	e := protocol.LogEntry{Account: acc, Index: idx, Prev: prev, Action: action, Device: raw,
		RecoveryPK: rpk, Issuer: issuer, IssuedAt: 1000 + idx}
	signEntry(priv, &e)
	return e
}

func (d *dev) envelope(acc protocol.Bytes16, kind byte) []byte {
	d.seq++
	b := append([]byte("LXE1"), 1, kind)
	b = append(b, acc[:]...)
	id := d.id()
	b = append(b, id[:]...)
	b = binary.BigEndian.AppendUint32(b, 0)
	b = binary.BigEndian.AppendUint64(b, d.seq)
	b = append(b, d.prev[:]...)
	body := make([]byte, 24+256+16)
	_, _ = rand.Read(body)
	b = append(b, body...)
	b = append(b, ed25519.Sign(d.priv, b)...)
	d.prev = protocol.EnvelopeHash(b)
	return b
}

// login 走一遍挑战-签名-令牌流程。
func (e *env) login(acc protocol.Bytes16, id protocol.Bytes16, priv ed25519.PrivateKey) (string, int) {
	var ch struct{ Challenge B64 }
	e.do("POST", "/v1/auth/challenge", "", idPair{acc, id}, &ch)
	var c [32]byte
	copy(c[:], ch.Challenge)
	sig := ed25519.Sign(priv, protocol.ChallengeMessage(origin, c))
	var tok struct {
		Token      string
		Restricted bool
	}
	code := e.do("POST", "/v1/auth/token", "", tokenReq{idPair{acc, id}, ch.Challenge, sig}, &tok)
	return tok.Token, code
}

func rnd(n int) []byte {
	b := make([]byte, n)
	_, _ = rand.Read(b)
	return b
}

func sha(parts ...[]byte) []byte {
	h := sha256.New()
	for _, p := range parts {
		h.Write(p)
	}
	return h.Sum(nil)
}

func edSign(d *dev, msg []byte) []byte { return ed25519.Sign(d.priv, msg) }

func itoa(n int64) string { return strconv.FormatInt(n, 10) }
