package store

import (
	"context"
	"crypto/rand"
	"errors"
	"path/filepath"
	"testing"
)

func rnd(n int) []byte {
	b := make([]byte, n)
	_, _ = rand.Read(b)
	return b
}

func open(t *testing.T) *Store {
	t.Helper()
	s, err := Open(context.Background(), filepath.Join(t.TempDir(), "t.db"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { s.Close() })
	return s
}

func account(t *testing.T, s *Store) []byte {
	t.Helper()
	ctx := context.Background()
	inv := rnd(32)
	if err := s.CreateInvite(ctx, inv, 0, 100); err != nil {
		t.Fatal(err)
	}
	acc := rnd(16)
	a := NewAccount{ID: acc, Genesis: []byte(`{"index":0}`), Keys: map[string][]byte{"recovery": rnd(80)}}
	if err := s.CreateAccount(ctx, inv, 10, a); err != nil {
		t.Fatal(err)
	}
	if err := s.CreateAccount(ctx, inv, 10, NewAccount{ID: rnd(16), Genesis: []byte("{}")}); !errors.Is(err, ErrExpired) {
		t.Fatalf("邀请码应只能用一次: %v", err)
	}
	return acc
}

func TestInviteExpiryAndReopen(t *testing.T) {
	ctx := context.Background()
	path := filepath.Join(t.TempDir(), "t.db")
	s, err := Open(ctx, path)
	if err != nil {
		t.Fatal(err)
	}
	inv := rnd(32)
	_ = s.CreateInvite(ctx, inv, 0, 100)
	if err := s.CreateAccount(ctx, inv, 100, NewAccount{ID: rnd(16), Genesis: []byte("{}")}); !errors.Is(err, ErrExpired) {
		t.Fatalf("过期邀请码应失败: %v", err)
	}
	s.Close()
	if s, err = Open(ctx, path); err != nil {
		t.Fatal(err)
	}
	s.Close()
}

func TestLogAppendOrderAndRevokeTokens(t *testing.T) {
	ctx := context.Background()
	s := open(t)
	acc := account(t, s)
	dev := rnd(16)
	if err := s.PutToken(ctx, rnd(32), Token{Account: acc, Device: dev, ExpiresAt: 1000}, 0); err != nil {
		t.Fatal(err)
	}
	if err := s.AppendLog(ctx, acc, 2, []byte("{}"), nil); !errors.Is(err, ErrConflict) {
		t.Fatalf("跳号应冲突: %v", err)
	}
	if err := s.AppendLog(ctx, acc, 1, []byte("{}"), dev); err != nil {
		t.Fatal(err)
	}
	log, _ := s.LoadLog(ctx, acc)
	if len(log) != 2 {
		t.Fatalf("日志长度 %d", len(log))
	}
	var n int
	_ = s.db.QueryRow("SELECT COUNT(*) FROM tokens").Scan(&n)
	if n != 0 {
		t.Fatal("撤销后令牌应被删除")
	}
}

func TestEnvelopeSequence(t *testing.T) {
	ctx := context.Background()
	s := open(t)
	acc := account(t, s)
	dev := rnd(16)
	e1 := Envelope{Device: dev, Seq: 1, Kind: 1, PrevHash: make([]byte, 32), Hash: rnd(32), Blob: rnd(300)}
	if dup, err := s.PutEnvelope(ctx, acc, e1, 1); err != nil || dup {
		t.Fatal(err, dup)
	}
	if dup, err := s.PutEnvelope(ctx, acc, e1, 1); err != nil || !dup {
		t.Fatal("重复上传应成功且标记为重复", err)
	}
	other := e1
	other.Hash = rnd(32)
	if _, err := s.PutEnvelope(ctx, acc, other, 1); !errors.Is(err, ErrConflict) {
		t.Fatalf("同序号不同内容应冲突: %v", err)
	}
	e3 := Envelope{Device: dev, Seq: 3, Kind: 1, PrevHash: e1.Hash, Hash: rnd(32), Blob: rnd(300)}
	if _, err := s.PutEnvelope(ctx, acc, e3, 1); !errors.Is(err, ErrGap) {
		t.Fatalf("跳号应失败: %v", err)
	}
	e2 := Envelope{Device: dev, Seq: 2, Kind: 2, PrevHash: rnd(32), Hash: rnd(32), Blob: rnd(300)}
	if _, err := s.PutEnvelope(ctx, acc, e2, 1); !errors.Is(err, ErrGap) {
		t.Fatalf("prev_hash 不符应失败: %v", err)
	}
	e2.PrevHash = e1.Hash
	if _, err := s.PutEnvelope(ctx, acc, e2, 2); err != nil {
		t.Fatal(err)
	}
	list, _ := s.ListEnvelopes(ctx, acc, 0, 10)
	if len(list) != 2 || list[0].Cursor >= list[1].Cursor {
		t.Fatalf("list %+v", list)
	}
	if more, _ := s.ListEnvelopes(ctx, acc, list[0].Cursor, 10); len(more) != 1 {
		t.Fatal("游标之后应只剩一条")
	}
	snap, err := s.LatestSnapshot(ctx, acc, 2)
	if err != nil || snap.Cursor != list[1].Cursor {
		t.Fatal("最新快照错误", err)
	}
}

func TestChallengeSingleUse(t *testing.T) {
	ctx := context.Background()
	s := open(t)
	c, acc, dev := rnd(32), rnd(16), rnd(16)
	_ = s.PutChallenge(ctx, c, acc, dev, 60)
	if err := s.TakeChallenge(ctx, c, acc, rnd(16), 1); !errors.Is(err, ErrExpired) {
		t.Fatal("其他设备不能使用挑战")
	}
	if err := s.TakeChallenge(ctx, c, acc, dev, 1); err != nil {
		t.Fatal(err)
	}
	if err := s.TakeChallenge(ctx, c, acc, dev, 1); !errors.Is(err, ErrExpired) {
		t.Fatal("挑战只能用一次")
	}
	c2 := rnd(32)
	_ = s.PutChallenge(ctx, c2, acc, dev, 60)
	if err := s.TakeChallenge(ctx, c2, acc, dev, 60); !errors.Is(err, ErrExpired) {
		t.Fatal("过期挑战应失败")
	}
}

func TestPairingStateAndAttempts(t *testing.T) {
	ctx := context.Background()
	s := open(t)
	acc := account(t, s)
	id, code := rnd(16), rnd(32)
	if err := s.CreatePairing(ctx, Pairing{ID: id, Account: acc, Mode: "sas", ExpiresAt: 600, State: "open", Data: "{}"}, code); err != nil {
		t.Fatal(err)
	}
	if _, err := s.FindPairingByCode(ctx, code, 1); err != nil {
		t.Fatal(err)
	}
	if err := s.AdvancePairing(ctx, id, "committed", "a", "{}", 1); !errors.Is(err, ErrConflict) {
		t.Fatal("状态不符应拒绝")
	}
	if err := s.AdvancePairing(ctx, id, "open", "committed", `{"c":1}`, 1); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 4; i++ {
		if dead, _ := s.FailAttempt(ctx, id, 5); dead {
			t.Fatal("过早作废")
		}
	}
	if dead, _ := s.FailAttempt(ctx, id, 5); !dead {
		t.Fatal("第 5 次失败应作废")
	}
	if _, err := s.FindPairingByCode(ctx, code, 1); !errors.Is(err, ErrNotFound) {
		t.Fatal("作废后配对码应失效")
	}
	if _, err := s.GetPairing(ctx, id, 600); !errors.Is(err, ErrNotFound) {
		t.Fatal("过期会话不可读")
	}
}

func TestPutTokenRejectsStaleLogHead(t *testing.T) {
	ctx := context.Background()
	s := open(t)
	acc := account(t, s)
	dev := rnd(16)
	if err := s.AppendLog(ctx, acc, 1, []byte("{}"), dev); err != nil {
		t.Fatal(err)
	}
	// 按旧链头（0）验证得到的令牌不得在撤销之后落库。
	if err := s.PutToken(ctx, rnd(32), Token{Account: acc, Device: dev, ExpiresAt: 1000}, 0); !errors.Is(err, ErrConflict) {
		t.Fatalf("旧链头应冲突: %v", err)
	}
	var n int
	_ = s.db.QueryRow("SELECT COUNT(*) FROM tokens").Scan(&n)
	if n != 0 {
		t.Fatal("不应写入令牌")
	}
	if err := s.PutToken(ctx, rnd(32), Token{Account: acc, Device: rnd(16), ExpiresAt: 1000}, 1); err != nil {
		t.Fatal(err)
	}
}
