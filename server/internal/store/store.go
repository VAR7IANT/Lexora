// Package store 是同步服务器的 SQLite 持久化层。服务器只保存密文与公开元数据，从不解密。
package store

import (
	"context"
	"database/sql"
	"errors"
	"fmt"

	_ "modernc.org/sqlite" // 纯 Go SQLite 驱动，无需 cgo。
)

// 存储层错误。
var (
	ErrNotFound = errors.New("记录不存在")
	ErrConflict = errors.New("与已有记录冲突")
	ErrExpired  = errors.New("已过期或已使用")
)

const schemaVersion = 1

const schema = `
CREATE TABLE invites (
    code_hash BLOB PRIMARY KEY,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE TABLE accounts (
    id BLOB PRIMARY KEY,
    created_at INTEGER NOT NULL
);
CREATE TABLE device_log (
    account BLOB NOT NULL REFERENCES accounts(id),
    idx INTEGER NOT NULL,
    entry BLOB NOT NULL,
    PRIMARY KEY (account, idx)
) WITHOUT ROWID;
CREATE TABLE challenges (
    challenge BLOB PRIMARY KEY,
    account BLOB NOT NULL,
    device BLOB NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE TABLE tokens (
    hash BLOB PRIMARY KEY,
    account BLOB NOT NULL,
    device BLOB NOT NULL,
    restricted INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX tokens_device ON tokens(account, device);
CREATE TABLE wrapped_keys (
    account BLOB NOT NULL REFERENCES accounts(id),
    epoch INTEGER NOT NULL,
    recipient TEXT NOT NULL,
    blob BLOB NOT NULL,
    PRIMARY KEY (account, epoch, recipient)
) WITHOUT ROWID;
CREATE TABLE envelopes (
    cursor INTEGER PRIMARY KEY AUTOINCREMENT,
    account BLOB NOT NULL REFERENCES accounts(id),
    device BLOB NOT NULL,
    seq INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    hash BLOB NOT NULL,
    blob BLOB NOT NULL,
    received_at INTEGER NOT NULL,
    UNIQUE (account, device, seq)
);
CREATE INDEX envelopes_kind ON envelopes(account, kind, cursor);
CREATE TABLE pairings (
    id BLOB PRIMARY KEY,
    account BLOB NOT NULL REFERENCES accounts(id),
    mode TEXT NOT NULL,
    code_hash BLOB,
    attempts INTEGER NOT NULL DEFAULT 0,
    expires_at INTEGER NOT NULL,
    state TEXT NOT NULL,
    data TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX pairings_code ON pairings(code_hash);
`

// Store 封装数据库连接。
type Store struct {
	db *sql.DB
}

// Open 打开（或新建）数据库文件，启用 WAL、外键与 secure_delete。
func Open(ctx context.Context, path string) (*Store, error) {
	dsn := fmt.Sprintf("file:%s?_pragma=journal_mode(WAL)&_pragma=foreign_keys(ON)"+
		"&_pragma=busy_timeout(5000)&_pragma=secure_delete(ON)&_pragma=synchronous(NORMAL)"+
		"&_txlock=immediate", path)
	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		return nil, err
	}
	db.SetMaxOpenConns(1) // SQLite 单写者；串行化避免 SQLITE_BUSY。
	s := &Store{db: db}
	if err := s.migrate(ctx); err != nil {
		db.Close()
		return nil, err
	}
	return s, nil
}

// Close 关闭数据库。
func (s *Store) Close() error { return s.db.Close() }

func (s *Store) migrate(ctx context.Context) error {
	return s.tx(ctx, func(tx *sql.Tx) error {
		var v int
		if err := tx.QueryRowContext(ctx, "PRAGMA user_version").Scan(&v); err != nil {
			return err
		}
		switch {
		case v == schemaVersion:
			return nil
		case v > schemaVersion:
			return fmt.Errorf("数据库架构版本 %d 高于本程序支持的 %d", v, schemaVersion)
		}
		if _, err := tx.ExecContext(ctx, schema); err != nil {
			return err
		}
		_, err := tx.ExecContext(ctx, fmt.Sprintf("PRAGMA user_version = %d", schemaVersion))
		return err
	})
}

func (s *Store) tx(ctx context.Context, fn func(*sql.Tx) error) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	if err := fn(tx); err != nil {
		_ = tx.Rollback()
		return err
	}
	return tx.Commit()
}
