package protocol

import (
	"encoding/json"
	"os"
	"testing"
)

// 跨语言测试向量由 Rust lexora-sync 生成（core/sync/tests/fixture.rs），Go 端必须同样验证通过。
func TestRustFixture(t *testing.T) {
	path := os.Getenv("LEXORA_FIXTURE")
	if path == "" {
		path = "../../../protocol/fixtures/device-log-v1.json"
	}
	raw, err := os.ReadFile(path)
	if os.IsNotExist(err) {
		t.Skip("测试向量尚未生成")
	}
	if err != nil {
		t.Fatal(err)
	}
	var f struct {
		Account Bytes16    `json:"account"`
		Entries []LogEntry `json:"entries"`
		Head    struct {
			Index uint64  `json:"index"`
			Hash  Bytes32 `json:"hash"`
		} `json:"head"`
		Active int `json:"active"`
	}
	if err := json.Unmarshal(raw, &f); err != nil {
		t.Fatal(err)
	}
	l, err := VerifyLog(f.Account, f.Entries)
	if err != nil {
		t.Fatal(err)
	}
	idx, h := l.Head()
	if idx != f.Head.Index || h != f.Head.Hash || len(l.Active) != f.Active {
		t.Fatalf("链头或有效设备不一致: %d %x %d", idx, h, len(l.Active))
	}
}
