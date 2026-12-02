package api

import (
	"crypto/rand"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"math/big"
	"net/http"
	"time"

	"github.com/VAR7IANT/lexora/server/internal/protocol"
	"github.com/VAR7IANT/lexora/server/internal/store"
)

// 配对（docs/sync-protocol.md §7.1）。服务器只按顺序转交公开数据并强制步骤次序；
// 认证由客户端完成（二维码 MAC 或带承诺的 SAS），服务器无法伪造。
const (
	pairingTTL      = 10 * time.Minute
	pairingAttempts = 5
)

// 状态：二维码 open → joined → done；SAS open → committed → a_revealed → b_revealed → done。
type pairData struct {
	B       *protocol.DevicePublic `json:"b,omitempty"`
	MAC     B64                    `json:"mac,omitempty"`
	CommitB B64                    `json:"commit_b,omitempty"`
	A       *protocol.DevicePublic `json:"a,omitempty"`
	NA      B64                    `json:"n_a,omitempty"`
	G       *protocol.Bytes32      `json:"g,omitempty"`
	NB      B64                    `json:"n_b,omitempty"`
}

func codeHash(code string) []byte {
	h := sha256.Sum256(append([]byte("lexora/pair-code/v1\x00"), code...))
	return h[:]
}

func (s *Server) createPairing(w http.ResponseWriter, r *http.Request) {
	se := sess(r)
	var req struct {
		Mode string `json:"mode"`
	}
	if !readJSON(w, r, 4096, &req) {
		return
	}
	if req.Mode != "qr" && req.Mode != "sas" {
		fail(w, http.StatusBadRequest, "配对方式无效")
		return
	}
	var id protocol.Bytes16
	if _, err := rand.Read(id[:]); err != nil {
		fail(w, http.StatusInternalServerError, "服务器内部错误")
		return
	}
	exp := s.cfg.Now().Add(pairingTTL).Unix()
	resp := map[string]any{"pairing_id": id, "expires_at": exp}
	var ch []byte
	if req.Mode == "sas" {
		n, err := rand.Int(rand.Reader, big.NewInt(100_000_000))
		if err != nil {
			fail(w, http.StatusInternalServerError, "服务器内部错误")
			return
		}
		code := fmt.Sprintf("%08d", n)
		ch = codeHash(code)
		resp["code"] = code
	}
	err := s.st.CreatePairing(r.Context(), store.Pairing{
		ID: id[:], Account: se.Account[:], Mode: req.Mode, ExpiresAt: exp, State: "open", Data: "{}",
	}, ch)
	if err != nil {
		s.storeErr(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, resp)
}

type joinReq struct {
	PairingID *protocol.Bytes16      `json:"pairing_id,omitempty"`
	Code      string                 `json:"code,omitempty"`
	Device    *protocol.DevicePublic `json:"device,omitempty"`
	MAC       B64                    `json:"mac,omitempty"`
}

// joinPairing：二维码方式提交 B 的公钥与 MAC；SAS 方式用配对码定位会话，返回 pairing_id。
func (s *Server) joinPairing(w http.ResponseWriter, r *http.Request) {
	var req joinReq
	if !readJSON(w, r, 4096, &req) {
		return
	}
	ctx := r.Context()
	now := s.cfg.Now().Unix()
	if req.Code != "" {
		p, err := s.st.FindPairingByCode(ctx, codeHash(req.Code), now)
		if err != nil || p.Mode != "sas" {
			fail(w, http.StatusNotFound, "配对码无效")
			return
		}
		if p.State != "open" {
			_, _ = s.st.FailAttempt(ctx, p.ID, pairingAttempts)
			fail(w, http.StatusConflict, "配对会话已被使用")
			return
		}
		var id protocol.Bytes16
		copy(id[:], p.ID)
		writeJSON(w, http.StatusOK, map[string]any{"pairing_id": id})
		return
	}
	if req.PairingID == nil || req.Device == nil || len(req.MAC) != 32 {
		fail(w, http.StatusBadRequest, "请求格式错误")
		return
	}
	p, err := s.st.GetPairing(ctx, req.PairingID[:], now)
	if err != nil || p.Mode != "qr" {
		fail(w, http.StatusNotFound, "配对会话不存在")
		return
	}
	data, _ := json.Marshal(pairData{B: req.Device, MAC: req.MAC})
	s.advance(w, r, p, "open", "joined", data)
}

func (s *Server) advance(w http.ResponseWriter, r *http.Request, p store.Pairing, from, to string, data []byte) {
	if err := s.st.AdvancePairing(r.Context(), p.ID, from, to, string(data), s.cfg.Now().Unix()); err != nil {
		s.storeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]string{"state": to})
}

func (s *Server) pairing(w http.ResponseWriter, r *http.Request) (store.Pairing, pairData, bool) {
	var id protocol.Bytes16
	var d pairData
	if err := id.UnmarshalText([]byte(r.PathValue("id"))); err != nil {
		fail(w, http.StatusNotFound, "配对会话不存在")
		return store.Pairing{}, d, false
	}
	p, err := s.st.GetPairing(r.Context(), id[:], s.cfg.Now().Unix())
	if err != nil {
		fail(w, http.StatusNotFound, "配对会话不存在")
		return p, d, false
	}
	if json.Unmarshal([]byte(p.Data), &d) != nil {
		fail(w, http.StatusInternalServerError, "服务器内部错误")
		return p, d, false
	}
	return p, d, true
}

// getPairing 返回会话状态与已提交的公开数据。pairing_id 为 128 位随机值，只在双方之间传递。
func (s *Server) getPairing(w http.ResponseWriter, r *http.Request) {
	p, d, ok := s.pairing(w, r)
	if !ok {
		return
	}
	var acc protocol.Bytes16
	copy(acc[:], p.Account)
	writeJSON(w, http.StatusOK, map[string]any{
		"mode": p.Mode, "state": p.State, "account_id": acc, "expires_at": p.ExpiresAt, "data": d,
	})
}

// commitPairing：SAS 第 2 步，B 提交承诺。
func (s *Server) commitPairing(w http.ResponseWriter, r *http.Request) {
	p, d, ok := s.pairing(w, r)
	if !ok {
		return
	}
	var req struct {
		Commit B64 `json:"commit"`
	}
	if !readJSON(w, r, 4096, &req) {
		return
	}
	if p.Mode != "sas" || len(req.Commit) != 32 {
		fail(w, http.StatusBadRequest, "请求格式错误")
		return
	}
	d.CommitB = req.Commit
	data, _ := json.Marshal(d)
	s.advance(w, r, p, "open", "committed", data)
}

// revealPairing：SAS 第 3 步由 A（需设备令牌）提交 n_A、公钥与日志头；
// 第 4 步由 B 公开公钥与 n_B，服务器先核对承诺，不符计一次失败。
func (s *Server) revealPairing(w http.ResponseWriter, r *http.Request) {
	p, d, ok := s.pairing(w, r)
	if !ok {
		return
	}
	var req struct {
		Device *protocol.DevicePublic `json:"device"`
		Nonce  B64                    `json:"nonce"`
		Head   *protocol.Bytes32      `json:"head,omitempty"`
	}
	if !readJSON(w, r, 4096, &req) {
		return
	}
	if p.Mode != "sas" || req.Device == nil || len(req.Nonce) != 32 {
		fail(w, http.StatusBadRequest, "请求格式错误")
		return
	}
	switch p.State {
	case "committed":
		se, code := s.lookup(r)
		if code != 0 || se.Restricted || string(se.Account[:]) != string(p.Account) ||
			protocol.DeviceID(req.Device.SignPK) != se.Device || req.Head == nil {
			fail(w, http.StatusForbidden, "只有发起配对的账户设备可以提交")
			return
		}
		d.A, d.NA, d.G = req.Device, req.Nonce, req.Head
		data, _ := json.Marshal(d)
		s.advance(w, r, p, "committed", "a_revealed", data)
	case "a_revealed":
		if !protocol.CheckPairCommit(d.CommitB, *req.Device, req.Nonce) {
			if dead, _ := s.st.FailAttempt(r.Context(), p.ID, pairingAttempts); dead {
				fail(w, http.StatusGone, "配对已作废")
				return
			}
			fail(w, http.StatusBadRequest, "承诺不符")
			return
		}
		d.B, d.NB = req.Device, req.Nonce
		data, _ := json.Marshal(d)
		s.advance(w, r, p, "a_revealed", "b_revealed", data)
	default:
		fail(w, http.StatusConflict, "步骤顺序错误")
	}
}

// approvePairing：A 追加 add 日志条目并上传封装密钥后调用；服务器确认 B 已在设备日志中。
func (s *Server) approvePairing(w http.ResponseWriter, r *http.Request) {
	se := sess(r)
	p, d, ok := s.pairing(w, r)
	if !ok {
		return
	}
	if string(se.Account[:]) != string(p.Account) {
		fail(w, http.StatusNotFound, "配对会话不存在")
		return
	}
	from := map[string]string{"qr": "joined", "sas": "b_revealed"}[p.Mode]
	if p.State != from || d.B == nil {
		fail(w, http.StatusConflict, "步骤顺序错误")
		return
	}
	l, err := s.loadLog(r.Context(), se.Account)
	if err != nil {
		s.storeErr(w, err)
		return
	}
	if got, ok := l.Active[protocol.DeviceID(d.B.SignPK)]; !ok || got != *d.B {
		fail(w, http.StatusConflict, "请先把新设备写入设备日志")
		return
	}
	data, _ := json.Marshal(d)
	s.advance(w, r, p, from, "done", data)
}
