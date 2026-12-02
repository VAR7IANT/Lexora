package api

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"net/http"
	"time"

	"github.com/VAR7IANT/lexora/server/internal/protocol"
	"github.com/VAR7IANT/lexora/server/internal/store"
)

const (
	challengeTTL     = 60 * time.Second
	recoveryTokenTTL = 15 * time.Minute
)

// loadLog 读取并从头验证设备日志。
func (s *Server) loadLog(ctx context.Context, acc protocol.Bytes16) (*protocol.DeviceLog, error) {
	raws, err := s.st.LoadLog(ctx, acc[:])
	if err != nil {
		return nil, err
	}
	entries := make([]protocol.LogEntry, len(raws))
	for i, raw := range raws {
		if err := json.Unmarshal(raw, &entries[i]); err != nil {
			return nil, err
		}
	}
	return protocol.VerifyLog(acc, entries)
}

type createAccountReq struct {
	Invite  string            `json:"invite"`
	Genesis protocol.LogEntry `json:"genesis"`
	Epoch   uint32            `json:"epoch"`
	Keys    map[string]B64    `json:"keys"`
}

func (s *Server) createAccount(w http.ResponseWriter, r *http.Request) {
	var req createAccountReq
	if !readJSON(w, r, MaxBody, &req) {
		return
	}
	l, err := protocol.VerifyLog(req.Genesis.Account, []protocol.LogEntry{req.Genesis})
	if err != nil {
		fail(w, http.StatusBadRequest, "创世日志无效")
		return
	}
	first := req.Genesis.Issuer.String()
	if len(req.Keys) != 2 || req.Keys["recovery"] == nil || req.Keys[first] == nil {
		fail(w, http.StatusBadRequest, "必须且只能包含发给恢复身份与首台设备的封装密钥")
		return
	}
	raw, _ := json.Marshal(l.Entries[0])
	inv := sha256.Sum256([]byte(req.Invite))
	err = s.st.CreateAccount(r.Context(), inv[:], s.cfg.Now().Unix(), store.NewAccount{
		ID: l.Account[:], Genesis: raw, Epoch: req.Epoch, Keys: toBytesMap(req.Keys),
	})
	if err != nil {
		s.storeErr(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{"account_id": l.Account})
}

func toBytesMap(m map[string]B64) map[string][]byte {
	out := make(map[string][]byte, len(m))
	for k, v := range m {
		out[k] = v
	}
	return out
}

type idPair struct {
	Account protocol.Bytes16 `json:"account_id"`
	Device  protocol.Bytes16 `json:"device_id"`
}

// challenge 不检查账户是否存在，避免借此探测账户；挑战 60 秒过期且只能使用一次。
func (s *Server) challenge(w http.ResponseWriter, r *http.Request) {
	var req idPair
	if !readJSON(w, r, 4096, &req) {
		return
	}
	var c [32]byte
	if _, err := rand.Read(c[:]); err != nil {
		fail(w, http.StatusInternalServerError, "服务器内部错误")
		return
	}
	exp := s.cfg.Now().Add(challengeTTL).Unix()
	if err := s.st.PutChallenge(r.Context(), c[:], req.Account[:], req.Device[:], exp); err != nil {
		s.storeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"challenge": B64(c[:]), "expires_at": exp})
}

type tokenReq struct {
	idPair
	Challenge B64 `json:"challenge"`
	Sig       B64 `json:"sig"`
}

func (s *Server) token(w http.ResponseWriter, r *http.Request) {
	var req tokenReq
	if !readJSON(w, r, 4096, &req) {
		return
	}
	denied := func() { fail(w, http.StatusUnauthorized, "认证失败") }
	if len(req.Challenge) != 32 || len(req.Sig) != 64 {
		denied()
		return
	}
	ctx := r.Context()
	now := s.cfg.Now()
	if err := s.st.TakeChallenge(ctx, req.Challenge, req.Account[:], req.Device[:], now.Unix()); err != nil {
		denied()
		return
	}
	l, err := s.loadLog(ctx, req.Account)
	if err != nil {
		denied()
		return
	}
	head, _ := l.Head()
	var pk protocol.Bytes32
	restricted := false
	ttl := s.cfg.TokenTTL
	if d, ok := l.Active[req.Device]; ok {
		pk = d.SignPK
	} else if req.Device == l.RecoveryID() {
		pk, restricted, ttl = l.RecoveryPK, true, recoveryTokenTTL
	} else {
		denied()
		return
	}
	var c [32]byte
	var sig protocol.Bytes64
	copy(c[:], req.Challenge)
	copy(sig[:], req.Sig)
	if !protocol.Verify(pk, protocol.ChallengeMessage(s.cfg.Origin, c), sig) {
		denied()
		return
	}
	var tok [32]byte
	if _, err := rand.Read(tok[:]); err != nil {
		fail(w, http.StatusInternalServerError, "服务器内部错误")
		return
	}
	sum := sha256.Sum256(tok[:])
	exp := now.Add(ttl).Unix()
	if err := s.st.PutToken(ctx, sum[:], store.Token{
		Account: req.Account[:], Device: req.Device[:], Restricted: restricted, ExpiresAt: exp,
	}, head); err != nil {
		if errors.Is(err, store.ErrConflict) {
			// 验证期间设备日志已变化：按失败处理，客户端重新认证。
			denied()
			return
		}
		s.storeErr(w, err)
		return
	}
	if restricted {
		s.log.Info("恢复身份认证", "account", req.Account.String()[:8])
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"token":      base64.RawURLEncoding.EncodeToString(tok[:]),
		"expires_at": exp,
		"restricted": restricted,
	})
}
