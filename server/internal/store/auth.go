package store

import (
	"context"
	"database/sql"
	"errors"
)

// PutChallenge 保存一次性认证挑战。
func (s *Store) PutChallenge(ctx context.Context, challenge, account, device []byte, expires int64) error {
	_, err := s.db.ExecContext(ctx,
		"INSERT INTO challenges (challenge, account, device, expires_at) VALUES (?, ?, ?, ?)",
		challenge, account, device, expires)
	return err
}

// TakeChallenge 取出并删除挑战；挑战必须属于同一账户与设备且未过期。
func (s *Store) TakeChallenge(ctx context.Context, challenge, account, device []byte, now int64) error {
	return s.tx(ctx, func(tx *sql.Tx) error {
		if _, err := tx.ExecContext(ctx, "DELETE FROM challenges WHERE expires_at <= ?", now); err != nil {
			return err
		}
		res, err := tx.ExecContext(ctx,
			"DELETE FROM challenges WHERE challenge = ? AND account = ? AND device = ?",
			challenge, account, device)
		if err != nil {
			return err
		}
		if n, _ := res.RowsAffected(); n != 1 {
			return ErrExpired
		}
		return nil
	})
}

// Token 是访问令牌的元数据；数据库只保存令牌的 SHA-256。
type Token struct {
	Account    []byte
	Device     []byte
	Restricted bool
	ExpiresAt  int64
}

// PutToken 保存令牌哈希，仅当设备日志链头仍是 logHead 时写入。
// 调用方据 logHead 时的日志验证了设备身份；若期间日志前进（例如该设备被撤销），
// 返回 ErrConflict，避免令牌在撤销之后才落库而逃过 AppendLog 的清理。
func (s *Store) PutToken(ctx context.Context, hash []byte, t Token, logHead uint64) error {
	res, err := s.db.ExecContext(ctx,
		`INSERT INTO tokens (hash, account, device, restricted, expires_at)
		 SELECT ?, ?, ?, ?, ?
		 WHERE (SELECT MAX(idx) FROM device_log WHERE account = ?) = ?`,
		hash, t.Account, t.Device, t.Restricted, t.ExpiresAt, t.Account, logHead)
	if err != nil {
		return err
	}
	n, err := res.RowsAffected()
	if err != nil {
		return err
	}
	if n != 1 {
		return ErrConflict
	}
	return nil
}

// LookupToken 按哈希查找未过期令牌。
func (s *Store) LookupToken(ctx context.Context, hash []byte, now int64) (Token, error) {
	var t Token
	err := s.db.QueryRowContext(ctx,
		"SELECT account, device, restricted, expires_at FROM tokens WHERE hash = ? AND expires_at > ?",
		hash, now).Scan(&t.Account, &t.Device, &t.Restricted, &t.ExpiresAt)
	if errors.Is(err, sql.ErrNoRows) {
		return t, ErrNotFound
	}
	return t, err
}

// PurgeExpired 清理过期的挑战、令牌、邀请码与配对会话。
func (s *Store) PurgeExpired(ctx context.Context, now int64) error {
	for _, q := range []string{
		"DELETE FROM challenges WHERE expires_at <= ?",
		"DELETE FROM tokens WHERE expires_at <= ?",
		"DELETE FROM invites WHERE expires_at <= ?",
		"DELETE FROM pairings WHERE expires_at <= ?",
	} {
		if _, err := s.db.ExecContext(ctx, q, now); err != nil {
			return err
		}
	}
	return nil
}

// DeleteToken 删除单个令牌（恢复令牌用过一次后立即作废）。
func (s *Store) DeleteToken(ctx context.Context, hash []byte) error {
	_, err := s.db.ExecContext(ctx, "DELETE FROM tokens WHERE hash = ?", hash)
	return err
}
