package store

import (
	"context"
	"database/sql"
	"errors"
)

// CreateInvite 保存一次性注册邀请码的哈希（服务器不保存邀请码原文）。
func (s *Store) CreateInvite(ctx context.Context, codeHash []byte, now, expires int64) error {
	_, err := s.db.ExecContext(ctx,
		"INSERT INTO invites (code_hash, created_at, expires_at) VALUES (?, ?, ?)",
		codeHash, now, expires)
	return err
}

// NewAccount 是创建账户所需的数据：创世日志条目与该纪元的封装密钥。
type NewAccount struct {
	ID      []byte
	Genesis []byte
	Epoch   uint32
	Keys    map[string][]byte
}

// CreateAccount 消耗邀请码并原子地写入账户、创世日志与封装密钥。
func (s *Store) CreateAccount(ctx context.Context, inviteHash []byte, now int64, a NewAccount) error {
	return s.tx(ctx, func(tx *sql.Tx) error {
		res, err := tx.ExecContext(ctx,
			"DELETE FROM invites WHERE code_hash = ? AND expires_at > ?", inviteHash, now)
		if err != nil {
			return err
		}
		if n, _ := res.RowsAffected(); n != 1 {
			return ErrExpired
		}
		if _, err := tx.ExecContext(ctx,
			"INSERT INTO accounts (id, created_at) VALUES (?, ?)", a.ID, now); err != nil {
			if isConstraint(err) {
				return ErrConflict
			}
			return err
		}
		if _, err := tx.ExecContext(ctx,
			"INSERT INTO device_log (account, idx, entry) VALUES (?, 0, ?)", a.ID, a.Genesis); err != nil {
			return err
		}
		return putKeys(ctx, tx, a.ID, a.Epoch, a.Keys)
	})
}

// LoadLog 按顺序返回账户的全部设备日志条目（JSON）。
func (s *Store) LoadLog(ctx context.Context, account []byte) ([][]byte, error) {
	rows, err := s.db.QueryContext(ctx,
		"SELECT entry FROM device_log WHERE account = ? ORDER BY idx", account)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out [][]byte
	for rows.Next() {
		var e []byte
		if err := rows.Scan(&e); err != nil {
			return nil, err
		}
		out = append(out, e)
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	if len(out) == 0 {
		return nil, ErrNotFound
	}
	return out, nil
}

// AppendLog 在 idx 位置追加条目；位置已被占用返回 ErrConflict（并发追加由客户端重新拉取后重试）。
// revoked 非空时同一事务内吊销该设备的全部令牌。
func (s *Store) AppendLog(ctx context.Context, account []byte, idx uint64, entry []byte, revoked []byte) error {
	return s.tx(ctx, func(tx *sql.Tx) error {
		var last sql.NullInt64
		if err := tx.QueryRowContext(ctx,
			"SELECT MAX(idx) FROM device_log WHERE account = ?", account).Scan(&last); err != nil {
			return err
		}
		if !last.Valid {
			return ErrNotFound
		}
		if uint64(last.Int64)+1 != idx {
			return ErrConflict
		}
		if _, err := tx.ExecContext(ctx,
			"INSERT INTO device_log (account, idx, entry) VALUES (?, ?, ?)", account, idx, entry); err != nil {
			return err
		}
		if revoked != nil {
			_, err := tx.ExecContext(ctx,
				"DELETE FROM tokens WHERE account = ? AND device = ?", account, revoked)
			return err
		}
		return nil
	})
}

func isConstraint(err error) bool {
	var c interface{ Code() int }
	// SQLITE_CONSTRAINT 的主错误码为 19，扩展码低 8 位相同。
	return errors.As(err, &c) && c.Code()&0xff == 19
}

// AccountMeta 是管理接口可见的账户元数据（不含任何内容）。
type AccountMeta struct {
	ID        []byte
	CreatedAt int64
	LogLen    int64
	Envelopes int64
	Bytes     int64
	LastSync  int64
}

// ListAccounts 列出所有账户的元数据。
func (s *Store) ListAccounts(ctx context.Context) ([]AccountMeta, error) {
	rows, err := s.db.QueryContext(ctx, `
		SELECT a.id, a.created_at,
		       (SELECT COUNT(*) FROM device_log d WHERE d.account = a.id),
		       (SELECT COUNT(*) FROM envelopes e WHERE e.account = a.id),
		       (SELECT COALESCE(SUM(LENGTH(blob)), 0) FROM envelopes e WHERE e.account = a.id),
		       (SELECT COALESCE(MAX(received_at), 0) FROM envelopes e WHERE e.account = a.id)
		FROM accounts a ORDER BY a.created_at`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []AccountMeta
	for rows.Next() {
		var m AccountMeta
		if err := rows.Scan(&m.ID, &m.CreatedAt, &m.LogLen, &m.Envelopes, &m.Bytes, &m.LastSync); err != nil {
			return nil, err
		}
		out = append(out, m)
	}
	return out, rows.Err()
}
