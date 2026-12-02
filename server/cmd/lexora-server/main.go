// lexora-server 是 Lexora 自托管同步服务器。它只保存密文与公开元数据，从不解密。
//
//	lexora-server serve  -db lexora.db -origin https://sync.example.org
//	lexora-server invite -db lexora.db
package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/VAR7IANT/lexora/server/internal/api"
	"github.com/VAR7IANT/lexora/server/internal/store"
)

func main() {
	log := slog.New(slog.NewTextHandler(os.Stderr, nil))
	cmd := "serve"
	args := os.Args[1:]
	if len(args) > 0 && args[0] != "" && args[0][0] != '-' {
		cmd, args = args[0], args[1:]
	}
	var err error
	switch cmd {
	case "serve":
		err = serve(args, log)
	case "invite":
		err = invite(args)
	default:
		err = fmt.Errorf("未知命令 %q（可用：serve、invite）", cmd)
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "错误：", err)
		os.Exit(1)
	}
}

func invite(args []string) error {
	fs := flag.NewFlagSet("invite", flag.ExitOnError)
	db := fs.String("db", "lexora.db", "数据库文件")
	ttl := fs.Duration("ttl", 7*24*time.Hour, "邀请码有效期")
	_ = fs.Parse(args)
	ctx := context.Background()
	st, err := store.Open(ctx, *db)
	if err != nil {
		return err
	}
	defer st.Close()
	code, h, err := api.NewInviteCode()
	if err != nil {
		return err
	}
	now := time.Now()
	if err := st.CreateInvite(ctx, h, now.Unix(), now.Add(*ttl).Unix()); err != nil {
		return err
	}
	fmt.Println(code)
	return nil
}

func serve(args []string, log *slog.Logger) error {
	fs := flag.NewFlagSet("serve", flag.ExitOnError)
	db := fs.String("db", "lexora.db", "数据库文件")
	listen := fs.String("listen", "127.0.0.1:8080", "同步 API 监听地址（建议置于 TLS 反向代理之后）")
	adminListen := fs.String("admin-listen", "127.0.0.1:8081", "管理接口监听地址；留空关闭")
	origin := fs.String("origin", "", "客户端配置的服务器地址，写入认证签名消息（必填）")
	trustProxy := fs.Bool("trust-proxy", false, "从 X-Forwarded-For 读取客户端 IP")
	certFile := fs.String("tls-cert", "", "TLS 证书（可选，直接提供 HTTPS）")
	keyFile := fs.String("tls-key", "", "TLS 私钥")
	_ = fs.Parse(args)
	if *origin == "" {
		return errors.New("必须指定 -origin")
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	st, err := store.Open(ctx, *db)
	if err != nil {
		return err
	}
	defer st.Close()
	srv := api.New(st, api.Config{Origin: *origin, TrustProxy: *trustProxy}, log)

	servers := []*http.Server{newHTTP(*listen, srv.Handler())}
	if *adminListen != "" {
		servers = append(servers, newHTTP(*adminListen, srv.AdminHandler(os.Getenv("LEXORA_ADMIN_TOKEN"))))
	}
	errc := make(chan error, len(servers))
	for i, hs := range servers {
		go func(i int, hs *http.Server) {
			log.Info("监听", "addr", hs.Addr, "admin", i == 1)
			var err error
			if i == 0 && *certFile != "" {
				err = hs.ListenAndServeTLS(*certFile, *keyFile)
			} else {
				err = hs.ListenAndServe()
			}
			if !errors.Is(err, http.ErrServerClosed) {
				errc <- err
			}
		}(i, hs)
	}
	go purge(ctx, st, log)
	select {
	case <-ctx.Done():
	case err = <-errc:
	}
	shutdown, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	for _, hs := range servers {
		_ = hs.Shutdown(shutdown)
	}
	return err
}

func newHTTP(addr string, h http.Handler) *http.Server {
	return &http.Server{
		Addr:              addr,
		Handler:           h,
		ReadHeaderTimeout: 10 * time.Second,
		ReadTimeout:       5 * time.Minute,
		WriteTimeout:      5 * time.Minute,
		IdleTimeout:       2 * time.Minute,
		MaxHeaderBytes:    16 << 10,
	}
}

func purge(ctx context.Context, st *store.Store, log *slog.Logger) {
	t := time.NewTicker(10 * time.Minute)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case now := <-t.C:
			if err := st.PurgeExpired(ctx, now.Unix()); err != nil {
				log.Error("清理过期数据失败", "err", err)
			}
		}
	}
}
