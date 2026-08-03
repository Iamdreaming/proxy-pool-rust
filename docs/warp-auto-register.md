# WARP 自动注册与 sing-box 编排

## 概述

proxy-pool 可自动注册 Cloudflare WARP 设备、生成 sing-box 配置,并通过 Docker socket
编排 `warp-<N>` 容器(MVP 由配置决定数量,默认 1),为网关提供 WARP SOCKS5 出口。
本特性替代先前依赖 `monius/docker-warp-socks` 静态容器、且其注册流程在失败时会产出
空字段 sing-box 配置导致启动崩溃(见 `outbounds[].local_address: ParseAddr("")`)的做法。

## 启用

在 `config/settings.yaml` 的 `warp` 段设置(取自 `config/settings.example.yaml` 的示范段):

```yaml
warp:
  instances:
    - { id: 1, host: "127.0.0.1", port: 1081 }
    - { id: 2, host: "127.0.0.1", port: 1082 }
    - { id: 3, host: "127.0.0.1", port: 1083 }
  # WARP auto-registration (optional). When enabled, proxy-pool registers WARP
  # devices, generates sing-box configs, and orchestrates sing-box containers via
  # the Docker API — replacing the static `instances` list above.
  auto_register:
    enabled: true               # default false; falls back to `instances` when off
    instances: 1                # desired WARP instances; architecture supports N
    image: "sagernet/sing-box:1.13.15"
    server: "engage.cloudflareclient.com"
    server_port: 2408
    mtu: 1408
    socks5_port_start: 9091   # incremented per instance
    config_dir: "deploy/warp/configs"
    accounts_dir: "deploy/warp/accounts"
    network: ""               # empty = default docker network
    reconcile_interval_sec: 60
    reregister_after_fail_streak: 3
```

默认 `enabled: false`(零回归:仍走 `warp.instances` 静态 SOCKS5 上游列表)。

## 工作机制

1. proxy-server 启动若 `warp.auto_register.enabled`,spawn WarpOrchestrator(reconcile 循环)。
2. orchestrator 调 Cloudflare `https://api.cloudflareclient.com/v0a2025/reg` 注册设备
   (X25519 密钥对),严格校验响应字段任一为空即失败——**不**产出空 config。
3. 账号持久化到 `deploy/warp/accounts/<id>.json`(重启复用,避免反复注册)。
4. 生成 sing-box config 写到 `deploy/warp/configs/warp-<id>.json`(wireguard + mixed inbound)。
5. 经 `/var/run/docker.sock` 创建并启动 `sagernet/sing-box:<version>` 容器(挂载 config),
   带标签 `managed-by=proxy-pool`,便于 orchestrator 识别自有容器。
6. 实例 upsert 进共享 `WarpBalancer` 列表,网关 round-robin healthy WARP 出口。
7. 健康检查连续失败达 `reregister_after_fail_streak` → 自动重新注册新账号 + 重建容器
   (in-flight 去抖,非阻塞)。

## 与 monius 静态方案的关系

- 旧 `warp-1` 静态服务块已从 `deploy/docker-compose.yml` 移除。
- orchestrator 启动时重建等价容器(名 `warp-1..N`,用官方 sing-box 镜像 + 我们的 config)。
- 升级迁移:更新 proxy-pool 镜像前,先 `docker compose -f deploy/docker-compose.yml down` 移除
  旧静态 warp-1(或重命名避让),避免与 orchestrator 创建的同名容器冲突。

## 镜像可达性

`sagernet/sing-box` 在国内网络可能拉取慢/失败。缓解:

- `warp.auto_register.image` 可指定镜像(换国内镜像代理或推到自有 registry)。
- 可先手动 `docker pull <image>` 预热。

dev 首次启用前确认镜像可达。

## 回滚

设 `warp.auto_register.enabled: false`(或删除 auto_register 段),proxy-pool 回退到
静态 `warp.instances` 行为。如需恢复 monius 单容器:

1. 重新加回 `deploy/docker-compose.yml` 的 `warp-1` 静态块(monius 镜像)。
2. `warp.auto_register.enabled: false`,`warp.instances: [{id:1, host:"warp-1", port:10800}]`。
3. `docker compose up -d warp-1`。

orchestrator 创建的 `managed-by=proxy-pool` 容器可用 `docker rm -f` 单独清理。

## 故障排查

- `/api/warp` 显示 0 实例:启动后首次 reconcile 前为空瞬态(正常);持续为 0 → 查日志
  `WARP orchestrator`(docker socket 缺失 / 镜像拉取失败 / 注册失败)。
- 注册失败(响应空字段):orchestrator 会 log error 且不创建容器,不产出崩溃 config;
  网络恢复后下次 reconcile 自动重试。
- 单实例不健康:连续失败达阈值自动 re-register;in-flight guard 避免重复触发。

## dev 验证(遵循 docs/dev-validation.md,不 SSH)

- 推送后经 GitHub Actions 构建镜像(`/api/status` 看 git_hash)。
- 更新后 `mcp__proxy-pool__warp_status` 确认 `healthy_count ≥ 1`。
- `mcp__proxy-pool__get_best_proxy` / `check_proxy` 抽样验证 WARP 出口可达
  (经 `https://www.cloudflare.com/cdn-cgi/trace` 见 `warp=on`)。
