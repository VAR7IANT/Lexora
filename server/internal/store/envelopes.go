package store

import (
	"bytes"
	"context"
	"database/sql"
	"errors"
)

// ErrGap 表示信封序号不连续或 prev_hash 与上一条不符。
var ErrGap = errors.New("序号不连续或哈希链不符")

func putKeys(ctx context.Context, tx *sql.Tx, account []byte, epoch uint32, keys map[string][]byte) error {
	for r, b := range keys {
		_, err := tx.ExecContext(ctx,
			`INSERT INTO wrapped_keys (account, epoch, recipient, blob) VALUES (?, ?, ?, ?)
			 ON CONFLICT (account, epoch, recipient) DO UPDATE SET blob = excluded.blob`,
			account, epoch, r, b)
		if err != nil {
			return err
		}
	}
	return nil
}

// PutKeys 上传某纪元的封装密钥集合（按接收者覆盖）。
func (s *Store) PutKeys(ctx context.Context, account []byte, epoch uint32, keys map[string][]byte) error {
	return s.tx(ctx, func(tx *sql.Tx) error { return putKeys(ctx, tx, account, epoch, keys) })
}

// GetKey 读取发给某接收者（设备 ID 十六进制或 "recovery"）的封装密钥。
func (s *Store) GetKey(ctx context.Context, account []byte, epoch uint32, recipient string) ([]byte, error) {
	var b []byte
	err := s.db.QueryRowContext(ctx,
		"SELECT blob FROM wrapped_keys WHERE account = ? AND epoch = ? AND recipient = ?",
		account, epoch, recipient).Scan(&b)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, ErrNotFound
	}
	return b, err
}

// Envelope 是待保存的信封及其已解析的元数据。
type Envelope struct {
	Device   []byte
	Seq      uint64
	Kind     byte
	PrevHash []byte
	Hash     []byte
	Blob     []byte
}

// PutEnvelope 保存信封：相同内容重复上传视为成功（返回 dup=true），
// 同一序号不同内容返回 ErrConflict，序号跳跃或 prev_hash 不符返回 ErrGap。
func (s *Store) PutEnvelope(ctx context.Context, account []byte, e Envelope, now int64) (dup bool, err error) {
	err = s.tx(ctx, func(tx *sql.Tx) error {
		var existing []byte
		err := tx.QueryRowContext(ctx,
			"SELECT hash FROM envelopes WHERE account = ? AND device = ? AND seq = ?",
			account, e.Device, e.Seq).Scan(&existing)
		switch {
		case err == nil:
			if bytes.Equal(existing, e.Hash) {
				dup = true
				return nil
			}
			return ErrConflict
		case !errors.Is(err, sql.ErrNoRows):
			return err
		}
		var lastSeq sql.NullInt64
		var lastHash []byte
		err = tx.QueryRowContext(ctx,
			"SELECT seq, hash FROM envelopes WHERE account = ? AND device = ? ORDER BY seq DESC LIMIT 1",
			account, e.Device).Scan(&lastSeq, &lastHash)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return err
		}
		if !lastSeq.Valid {
			lastHash = make([]byte, 32)
		}
		if uint64(lastSeq.Int64)+1 != e.Seq || !bytes.Equal(lastHash, e.PrevHash) {
			return ErrGap
		}
		_, err = tx.ExecContext(ctx,
			`INSERT INTO envelopes (account, device, seq, kind, hash, blob, received_at)
			 VALUES (?, ?, ?, ?, ?, ?, ?)`,
			account, e.Device, e.Seq, e.Kind, e.Hash, e.Blob, now)
		return err
	})
	return dup, err
}

// Stored 是拉取结果中的一条信封。
type Stored struct {
	Cursor int64
	Blob   []byte
}

// ListEnvelopes 返回游标之后的信封，按游标递增。
func (s *Store) ListEnvelopes(ctx context.Context, account []byte, after int64, limit int) ([]Stored, error) {
	rows, err := s.db.QueryContext(ctx,
		"SELECT cursor, blob FROM envelopes WHERE account = ? AND cursor > ? ORDER BY cursor LIMIT ?",
		account, after, limit)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []Stored
	for rows.Next() {
		var r Stored
		if err := rows.Scan(&r.Cursor, &r.Blob); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

// LatestSnapshot 返回账户最新的快照信封。
func (s *Store) LatestSnapshot(ctx context.Context, account []byte, kind byte) (Stored, error) {
	var r Stored
	err := s.db.QueryRowContext(ctx,
		"SELECT cursor, blob FROM envelopes WHERE account = ? AND kind = ? ORDER BY cursor DESC LIMIT 1",
		account, kind).Scan(&r.Cursor, &r.Blob)
	if errors.Is(err, sql.ErrNoRows) {
		return r, ErrNotFound
	}
	return r, err
}

// Usage 返回账户的元数据统计（供管理接口使用，不含内容）。
func (s *Store) Usage(ctx context.Context, account []byte) (count, bytes, last int64, err error) {
	err = s.db.QueryRowContext(ctx,
		"SELECT COUNT(*), COALESCE(SUM(LENGTH(blob)), 0), COALESCE(MAX(received_at), 0) FROM envelopes WHERE account = ?",
		account).Scan(&count, &bytes, &last)
	return
}
