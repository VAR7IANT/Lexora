// Package api 实现 LXS v1 同步协议的 HTTP 接口（docs/sync-protocol.md §11）。
// 服务器只验证签名、顺序与权限，从不接触明文或私钥。
package api

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"log/slog"
	"net"
	"net/http"
	"strings"
	"time"

	"github.com/VAR7IANT/lexora/server/internal/protocol"
	"github.com/VAR7IANT/lexora/server/internal/store"
)

// 请求体上限。
const (
	MaxBody     = 4 << 20
	MaxSnapshot = 64 << 20
)

// Config 是 API 配置。
type Config struct {
	// Origin 是写入认证签名消息的服务器地址，必须与客户端配置一致。
	Origin string
	// TrustProxy 为 true 时从 X-Forwarded-For 读取客户端 IP（仅在受信任的反向代理后使用）。
	TrustProxy bool
	TokenTTL   time.Duration
	Now        func() time.Time
}

// Server 是 HTTP 处理器。
type Server struct {
	cfg  Config
	st   *store.Store
	auth *limiter
	join *limiter
	log  *slog.Logger
}

// New 创建 API 服务器。
func New(st *store.Store, cfg Config, log *slog.Logger) *Server {
	if cfg.TokenTTL == 0 {
		cfg.TokenTTL = time.Hour
	}
	if cfg.Now == nil {
		cfg.Now = time.Now
	}
	return &Server{
		cfg:  cfg,
		st:   st,
		auth: newLimiter(20, time.Minute),
		join: newLimiter(5, 10*time.Minute),
		log:  log,
	}
}

// Handler 返回路由。
func (s *Server) Handler() http.Handler {
	m := http.NewServeMux()
	m.HandleFunc("GET /v1/health", func(w http.ResponseWriter, _ *http.Request) {
		writeJSON(w, http.StatusOK, map[string]string{"status": "ok", "protocol": "lxs/1"})
	})
	m.HandleFunc("POST /v1/accounts", s.limited(s.auth, s.createAccount))
	m.HandleFunc("POST /v1/auth/challenge", s.limited(s.auth, s.challenge))
	m.HandleFunc("POST /v1/auth/token", s.limited(s.auth, s.token))
	m.HandleFunc("GET /v1/device-log", s.authed(true, s.getLog))
	m.HandleFunc("POST /v1/device-log", s.authed(true, s.appendLog))
	m.HandleFunc("GET /v1/keys/{epoch}", s.authed(true, s.getKey))
	m.HandleFunc("PUT /v1/keys/{epoch}", s.authed(false, s.putKeys))
	m.HandleFunc("POST /v1/envelopes", s.authed(false, s.postEnvelopes))
	m.HandleFunc("GET /v1/envelopes", s.authed(false, s.listEnvelopes))
	m.HandleFunc("GET /v1/snapshots/latest", s.authed(false, s.latestSnapshot))
	m.HandleFunc("GET /v1/heads", s.authed(true, s.heads))
	m.HandleFunc("POST /v1/pairing", s.authed(false, s.createPairing))
	m.HandleFunc("POST /v1/pairing/join", s.limited(s.join, s.joinPairing))
	m.HandleFunc("GET /v1/pairing/{id}", s.limited(s.auth, s.getPairing))
	m.HandleFunc("POST /v1/pairing/{id}/commit", s.limited(s.auth, s.commitPairing))
	m.HandleFunc("POST /v1/pairing/{id}/reveal", s.limited(s.auth, s.revealPairing))
	m.HandleFunc("POST /v1/pairing/{id}/approve", s.authed(false, s.approvePairing))
	return securityHeaders(m)
}

func securityHeaders(h http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Cache-Control", "no-store")
		w.Header().Set("X-Content-Type-Options", "nosniff")
		h.ServeHTTP(w, r)
	})
}

// ---- 请求上下文与认证 ----

type ctxKey struct{}

// session 是已认证的请求主体。
type session struct {
	Account    protocol.Bytes16
	Device     protocol.Bytes16
	Restricted bool
	TokenHash  []byte
}

func sess(r *http.Request) session { return r.Context().Value(ctxKey{}).(session) }

// lookup 校验 Bearer 令牌并返回会话；失败时返回 HTTP 状态码。
func (s *Server) lookup(r *http.Request) (session, int) {
	raw, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	tok, err := base64.RawURLEncoding.DecodeString(raw)
	if !ok || err != nil || len(tok) != 32 {
		return session{}, http.StatusUnauthorized
	}
	sum := sha256.Sum256(tok)
	t, err := s.st.LookupToken(r.Context(), sum[:], s.cfg.Now().Unix())
	if err != nil {
		return session{}, http.StatusUnauthorized
	}
	var se session
	copy(se.Account[:], t.Account)
	copy(se.Device[:], t.Device)
	se.Restricted = t.Restricted
	se.TokenHash = sum[:]
	return se, 0
}

// authed 要求有效令牌；allowRestricted 为 false 时拒绝恢复身份的受限令牌。
func (s *Server) authed(allowRestricted bool, h http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		se, code := s.lookup(r)
		if code != 0 {
			fail(w, code, "令牌无效或已过期")
			return
		}
		if se.Restricted && !allowRestricted {
			fail(w, http.StatusForbidden, "恢复令牌不能执行此操作")
			return
		}
		h(w, r.WithContext(context.WithValue(r.Context(), ctxKey{}, se)))
	}
}

func (s *Server) limited(l *limiter, h http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if !l.allow(s.clientIP(r), s.cfg.Now()) {
			w.Header().Set("Retry-After", "60")
			fail(w, http.StatusTooManyRequests, "请求过于频繁")
			return
		}
		h(w, r)
	}
}

func (s *Server) clientIP(r *http.Request) string {
	if s.cfg.TrustProxy {
		if f := r.Header.Get("X-Forwarded-For"); f != "" {
			return strings.TrimSpace(strings.Split(f, ",")[0])
		}
	}
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	if err != nil {
		return r.RemoteAddr
	}
	return host
}

// ---- JSON 工具 ----

func readJSON(w http.ResponseWriter, r *http.Request, limit int64, v any) bool {
	dec := json.NewDecoder(http.MaxBytesReader(w, r.Body, limit))
	dec.DisallowUnknownFields()
	if err := dec.Decode(v); err != nil {
		var tooBig *http.MaxBytesError
		if errors.As(err, &tooBig) {
			fail(w, http.StatusRequestEntityTooLarge, "请求体过大")
		} else {
			fail(w, http.StatusBadRequest, "请求格式错误")
		}
		return false
	}
	return true
}

func writeJSON(w http.ResponseWriter, code int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	_ = json.NewEncoder(w).Encode(v)
}

func fail(w http.ResponseWriter, code int, msg string) {
	writeJSON(w, code, map[string]string{"error": msg})
}

// storeErr 把存储层错误映射为 HTTP 状态；内部错误只记录类型，不回显细节。
func (s *Server) storeErr(w http.ResponseWriter, err error) {
	switch {
	case errors.Is(err, store.ErrNotFound):
		fail(w, http.StatusNotFound, "不存在")
	case errors.Is(err, store.ErrConflict), errors.Is(err, store.ErrGap):
		fail(w, http.StatusConflict, err.Error())
	case errors.Is(err, store.ErrExpired):
		fail(w, http.StatusGone, "已过期或已使用")
	default:
		s.log.Error("存储错误", "err", err)
		fail(w, http.StatusInternalServerError, "服务器内部错误")
	}
}

// B64 是 Base64url（无填充）编码的二进制字段。
type B64 []byte

func (b B64) MarshalJSON() ([]byte, error) {
	return json.Marshal(base64.RawURLEncoding.EncodeToString(b))
}

func (b *B64) UnmarshalJSON(d []byte) error {
	var s string
	if err := json.Unmarshal(d, &s); err != nil {
		return err
	}
	v, err := base64.RawURLEncoding.DecodeString(s)
	*b = v
	return err
}
