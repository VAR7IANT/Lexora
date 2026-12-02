package api

import (
	"encoding/json"
	"net/http"

	"github.com/VAR7IANT/lexora/server/internal/protocol"
)

func (s *Server) getLog(w http.ResponseWriter, r *http.Request) {
	l, err := s.loadLog(r.Context(), sess(r).Account)
	if err != nil {
		s.storeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"entries": l.Entries})
}

func (s *Server) appendLog(w http.ResponseWriter, r *http.Request) {
	se := sess(r)
	var req struct {
		Entry protocol.LogEntry `json:"entry"`
	}
	if !readJSON(w, r, MaxBody, &req) {
		return
	}
	ctx := r.Context()
	l, err := s.loadLog(ctx, se.Account)
	if err != nil {
		s.storeErr(w, err)
		return
	}
	// 恢复令牌只能以恢复身份签发；设备令牌只能提交本设备签发的条目。
	if req.Entry.Issuer != se.Device {
		fail(w, http.StatusForbidden, "签发者与令牌不符")
		return
	}
	before := make(map[protocol.Bytes16]bool, len(l.Active))
	for id := range l.Active {
		before[id] = true
	}
	if err := l.Append(req.Entry); err != nil {
		fail(w, http.StatusBadRequest, err.Error())
		return
	}
	var revoked []byte
	for id := range before {
		if _, ok := l.Active[id]; !ok {
			revoked = append([]byte(nil), id[:]...)
		}
	}
	e := l.Entries[len(l.Entries)-1]
	raw, _ := json.Marshal(e)
	if err := s.st.AppendLog(ctx, se.Account[:], e.Index, raw, revoked); err != nil {
		s.storeErr(w, err)
		return
	}
	if se.Restricted {
		_ = s.st.DeleteToken(ctx, se.TokenHash)
	}
	idx, h := l.Head()
	writeJSON(w, http.StatusOK, map[string]any{"index": idx, "head": h})
}
