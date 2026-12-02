package api

import (
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base32"
	"encoding/hex"
	"net/http"
	"strings"
	"time"
)

// NewInviteCode 生成一次性注册邀请码（160 位随机），返回原文与保存用的哈希。
func NewInviteCode() (string, []byte, error) {
	var b [20]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", nil, err
	}
	code := strings.ToLower(base32.StdEncoding.WithPadding(base32.NoPadding).EncodeToString(b[:]))
	h := sha256.Sum256([]byte(code))
	return code, h[:], nil
}

// AdminHandler 是独立监听地址上的管理接口：只暴露元数据，看不到任何内容。
// token 为空时拒绝所有请求。
func (s *Server) AdminHandler(token string) http.Handler {
	m := http.NewServeMux()
	m.HandleFunc("GET /admin/v1/accounts", s.adminAccounts)
	m.HandleFunc("POST /admin/v1/invites", s.adminInvite)
	want := sha256.Sum256([]byte(token))
	return securityHeaders(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		sum := sha256.Sum256([]byte(got))
		if token == "" || !ok || subtle.ConstantTimeCompare(sum[:], want[:]) != 1 {
			fail(w, http.StatusUnauthorized, "未认证")
			return
		}
		m.ServeHTTP(w, r)
	}))
}

func (s *Server) adminAccounts(w http.ResponseWriter, r *http.Request) {
	list, err := s.st.ListAccounts(r.Context())
	if err != nil {
		s.storeErr(w, err)
		return
	}
	out := make([]map[string]any, len(list))
	for i, a := range list {
		out[i] = map[string]any{
			"account_id": hex.EncodeToString(a.ID), "created_at": a.CreatedAt,
			"log_entries": a.LogLen, "envelopes": a.Envelopes, "bytes": a.Bytes, "last_sync": a.LastSync,
		}
	}
	writeJSON(w, http.StatusOK, map[string]any{"accounts": out})
}

func (s *Server) adminInvite(w http.ResponseWriter, r *http.Request) {
	code, h, err := NewInviteCode()
	if err != nil {
		fail(w, http.StatusInternalServerError, "服务器内部错误")
		return
	}
	now := s.cfg.Now()
	exp := now.Add(7 * 24 * time.Hour).Unix()
	if err := s.st.CreateInvite(r.Context(), h, now.Unix(), exp); err != nil {
		s.storeErr(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{"invite": code, "expires_at": exp})
}
