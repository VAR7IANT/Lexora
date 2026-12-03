package store

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/hex"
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

// Heads 汇总账户的公开同步元数据：各设备已保存的最大信封序号、设备日志最大序号
// 与已上传封装密钥的最大纪元。客户端据此检测服务器回滚（§9）并决定要取回哪些纪元密钥。
type Heads struct {
	Devices  map[string]uint64
	LogIndex uint64
	Epoch    *uint32
}

// Heads 读取账户的同步元数据（单一读事务，保证各项一致）。
func (s *Store) Heads(ctx context.Context, account []byte) (Heads, error) {
	h := Heads{Devices: map[string]uint64{}}
	err := s.tx(ctx, func(tx *sql.Tx) error {
		var idx sql.NullInt64
		if err := tx.QueryRowContext(ctx,
			"SELECT MAX(idx) FROM device_log WHERE account = ?", account).Scan(&idx); err != nil {
			return err
		}
		if !idx.Valid {
			return ErrNotFound
		}
		h.LogIndex = uint64(idx.Int64)
		var ep sql.NullInt64
		if err := tx.QueryRowContext(ctx,
			"SELECT MAX(epoch) FROM wrapped_keys WHERE account = ?", account).Scan(&ep); err != nil {
			return err
		}
		if ep.Valid {
			e := uint32(ep.Int64)
			h.Epoch = &e
		}
		rows, err := tx.QueryContext(ctx,
			"SELECT device, MAX(seq) FROM envelopes WHERE account = ? GROUP BY device", account)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			var dev []byte
			var seq int64
			if err := rows.Scan(&dev, &seq); err != nil {
				return err
			}
			h.Devices[hex.EncodeToString(dev)] = uint64(seq)
		}
		return rows.Err()
	})
	return h, err
}
