package api

import (
	"net/http"
	"strconv"

	"github.com/VAR7IANT/lexora/server/internal/protocol"
	"github.com/VAR7IANT/lexora/server/internal/store"
)

func parseEpoch(r *http.Request) (uint32, bool) {
	v, err := strconv.ParseUint(r.PathValue("epoch"), 10, 32)
	return uint32(v), err == nil
}

// getKey 返回发给本设备的封装密钥；恢复令牌只能读取 recipient=recovery。
func (s *Server) getKey(w http.ResponseWriter, r *http.Request) {
	se := sess(r)
	epoch, ok := parseEpoch(r)
	if !ok {
		fail(w, http.StatusBadRequest, "纪元无效")
		return
	}
	recipient := se.Device.String()
	if r.URL.Query().Get("recipient") == "recovery" {
		recipient = "recovery"
	}
	if se.Restricted != (recipient == "recovery") {
		fail(w, http.StatusForbidden, "无权读取该封装密钥")
		return
	}
	b, err := s.st.GetKey(r.Context(), se.Account[:], epoch, recipient)
	if err != nil {
		s.storeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"epoch": epoch, "wrapped": B64(b)})
}

// putKeys 上传某纪元的封装密钥；接收者只能是当前有效设备或恢复身份。
func (s *Server) putKeys(w http.ResponseWriter, r *http.Request) {
	se := sess(r)
	epoch, ok := parseEpoch(r)
	if !ok {
		fail(w, http.StatusBadRequest, "纪元无效")
		return
	}
	var req struct {
		Keys map[string]B64 `json:"keys"`
	}
	if !readJSON(w, r, MaxBody, &req) {
		return
	}
	l, err := s.loadLog(r.Context(), se.Account)
	if err != nil {
		s.storeErr(w, err)
		return
	}
	valid := map[string]bool{"recovery": true}
	for id := range l.Active {
		valid[id.String()] = true
	}
	for k, v := range req.Keys {
		if !valid[k] || len(v) == 0 || len(v) > 4096 {
			fail(w, http.StatusBadRequest, "接收者无效")
			return
		}
	}
	if len(req.Keys) == 0 {
		fail(w, http.StatusBadRequest, "没有封装密钥")
		return
	}
	if err := s.st.PutKeys(r.Context(), se.Account[:], epoch, toBytesMap(req.Keys)); err != nil {
		s.storeErr(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

type envResult struct {
	Status string `json:"status"`
	Error  string `json:"error,omitempty"`
}

// postEnvelopes 批量上传：逐条校验格式、账户、发送设备与签名，按顺序写入，遇错停止。
func (s *Server) postEnvelopes(w http.ResponseWriter, r *http.Request) {
	se := sess(r)
	var req struct {
		Envelopes []B64 `json:"envelopes"`
	}
	if !readJSON(w, r, MaxSnapshot, &req) {
		return
	}
	ctx := r.Context()
	l, err := s.loadLog(ctx, se.Account)
	if err != nil {
		s.storeErr(w, err)
		return
	}
	dev, ok := l.Active[se.Device]
	if !ok {
		fail(w, http.StatusForbidden, "设备已被撤销")
		return
	}
	results := make([]envResult, 0, len(req.Envelopes))
	status := http.StatusOK
	for _, b := range req.Envelopes {
		h, err := protocol.ParseHeader(b)
		switch {
		case err != nil:
			status = http.StatusBadRequest
		case h.Account != se.Account || h.Device != se.Device:
			status = http.StatusForbidden
		case h.Kind != protocol.KindSnapshot && len(b) > MaxBody:
			status = http.StatusRequestEntityTooLarge
		case !protocol.VerifyEnvelope(b, dev.SignPK):
			status = http.StatusBadRequest
		}
		if status != http.StatusOK {
			results = append(results, envResult{Status: "rejected", Error: http.StatusText(status)})
			break
		}
		hash := protocol.EnvelopeHash(b)
		dup, err := s.st.PutEnvelope(ctx, se.Account[:], store.Envelope{
			Device: h.Device[:], Seq: h.Seq, Kind: h.Kind,
			PrevHash: h.PrevHash[:], Hash: hash[:], Blob: b,
		}, s.cfg.Now().Unix())
		if err != nil {
			if err == store.ErrConflict || err == store.ErrGap {
				status = http.StatusConflict
				results = append(results, envResult{Status: "rejected", Error: err.Error()})
				break
			}
			s.storeErr(w, err)
			return
		}
		if dup {
			results = append(results, envResult{Status: "duplicate"})
		} else {
			results = append(results, envResult{Status: "stored"})
		}
	}
	writeJSON(w, status, map[string]any{"results": results})
}

type storedJSON struct {
	Cursor int64 `json:"cursor"`
	Data   B64   `json:"data"`
}

func (s *Server) listEnvelopes(w http.ResponseWriter, r *http.Request) {
	se := sess(r)
	q := r.URL.Query()
	after, _ := strconv.ParseInt(q.Get("after"), 10, 64)
	limit, _ := strconv.Atoi(q.Get("limit"))
	if limit <= 0 || limit > 1000 {
		limit = 200
	}
	rows, err := s.st.ListEnvelopes(r.Context(), se.Account[:], max(after, 0), limit)
	if err != nil {
		s.storeErr(w, err)
		return
	}
	out := make([]storedJSON, len(rows))
	next := after
	for i, row := range rows {
		out[i] = storedJSON{Cursor: row.Cursor, Data: row.Blob}
		next = row.Cursor
	}
	writeJSON(w, http.StatusOK, map[string]any{"envelopes": out, "next": next, "more": len(rows) == limit})
}

func (s *Server) latestSnapshot(w http.ResponseWriter, r *http.Request) {
	se := sess(r)
	row, err := s.st.LatestSnapshot(r.Context(), se.Account[:], protocol.KindSnapshot)
	if err != nil {
		s.storeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, storedJSON{Cursor: row.Cursor, Data: row.Blob})
}

// heads 返回账户的公开同步元数据（§9）：各设备最大序号、设备日志最大序号、最大纪元。
// 客户端用它检测服务器回滚：任一值低于本地已验证的记录即视为回滚。
// 恢复令牌也可读取（只含元数据），以便恢复流程确定需要解封哪些纪元。
func (s *Server) heads(w http.ResponseWriter, r *http.Request) {
	se := sess(r)
	h, err := s.st.Heads(r.Context(), se.Account[:])
	if err != nil {
		s.storeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"devices": h.Devices, "log_index": h.LogIndex, "epoch": h.Epoch,
	})
}
