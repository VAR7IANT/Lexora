package store

import (
	"context"
	"database/sql"
	"errors"
)

// Pairing 是一次配对会话。Data 是各步骤提交的公开数据（JSON），服务器只按顺序转交。
type Pairing struct {
	ID        []byte
	Account   []byte
	Mode      string
	Attempts  int
	ExpiresAt int64
	State     string
	Data      string
}

// CreatePairing 新建配对会话。codeHash 仅 SAS 方式使用（配对码的哈希）。
func (s *Store) CreatePairing(ctx context.Context, p Pairing, codeHash []byte) error {
	_, err := s.db.ExecContext(ctx,
		`INSERT INTO pairings (id, account, mode, code_hash, expires_at, state, data)
		 VALUES (?, ?, ?, ?, ?, ?, ?)`,
		p.ID, p.Account, p.Mode, codeHash, p.ExpiresAt, p.State, p.Data)
	if isConstraint(err) {
		return ErrConflict
	}
	return err
}

// GetPairing 读取未过期的配对会话。
func (s *Store) GetPairing(ctx context.Context, id []byte, now int64) (Pairing, error) {
	return scanPairing(s.db.QueryRowContext(ctx,
		`SELECT id, account, mode, attempts, expires_at, state, data FROM pairings
		 WHERE id = ? AND expires_at > ?`, id, now))
}

// FindPairingByCode 按配对码哈希查找未过期的 SAS 会话。
func (s *Store) FindPairingByCode(ctx context.Context, codeHash []byte, now int64) (Pairing, error) {
	return scanPairing(s.db.QueryRowContext(ctx,
		`SELECT id, account, mode, attempts, expires_at, state, data FROM pairings
		 WHERE code_hash = ? AND expires_at > ?`, codeHash, now))
}

func scanPairing(row *sql.Row) (Pairing, error) {
	var p Pairing
	err := row.Scan(&p.ID, &p.Account, &p.Mode, &p.Attempts, &p.ExpiresAt, &p.State, &p.Data)
	if errors.Is(err, sql.ErrNoRows) {
		return p, ErrNotFound
	}
	return p, err
}

// AdvancePairing 仅当会话仍处于 from 状态时切换到 to 并写入新数据，保证步骤顺序。
// 进入终态后清除配对码，配对码只能使用一次。
func (s *Store) AdvancePairing(ctx context.Context, id []byte, from, to, data string, now int64) error {
	res, err := s.db.ExecContext(ctx,
		`UPDATE pairings SET state = ?, data = ?,
		     code_hash = CASE WHEN ? IN ('done', 'failed') THEN NULL ELSE code_hash END
		 WHERE id = ? AND state = ? AND expires_at > ?`,
		to, data, to, id, from, now)
	if err != nil {
		return err
	}
	if n, _ := res.RowsAffected(); n != 1 {
		return ErrConflict
	}
	return nil
}

// FailAttempt 记录一次失败；达到上限时作废会话。返回会话是否已作废。
func (s *Store) FailAttempt(ctx context.Context, id []byte, max int) (bool, error) {
	var dead bool
	err := s.tx(ctx, func(tx *sql.Tx) error {
		var n int
		if err := tx.QueryRowContext(ctx,
			"UPDATE pairings SET attempts = attempts + 1 WHERE id = ? RETURNING attempts", id).Scan(&n); err != nil {
			if errors.Is(err, sql.ErrNoRows) {
				return ErrNotFound
			}
			return err
		}
		if n >= max {
			dead = true
			_, err := tx.ExecContext(ctx,
				"UPDATE pairings SET state = 'failed', code_hash = NULL WHERE id = ?", id)
			return err
		}
		return nil
	})
	return dead, err
}
