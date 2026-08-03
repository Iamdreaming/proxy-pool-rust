# WARP 自动注册与 sing-box 配置生成

## Goal

让 proxy-pool 自身接管 WARP 出口的完整生命周期:**自动注册 WARP 设备(X25519 密钥对 + Cloudflare API)→ 生成 sing-box 配置 → 通过 Docker API 编排 warp-N 容器 → 健康检查并接入现有 WarpBalancer**。消除人工注册并回填 `local_address`/`private_key`/`peer_public_key`/`reserved` 四个账号字节的现状,并杜绝"注册失败产出空字段 config 导致 sing-box 启动即崩"的回归路径。

## Background

### 触发场景

服务器 `/etc/sing-box/config.json` 因 wireguard outbound(outbounds[3])四个账号字段全空而崩溃:

```
FATAL outbounds[3].local_address: ParseAddr(""): unable to parse IP
```

根因:该 config 由"注册 → 模板渲染"链路产出,注册步骤未拿到数据时未拦截,占位符原样产出 `"/32"` `"/128"` 与空私钥/公钥。崩溃 config 特征(9091 入站 / engage.cloudflareclient.com:2408)与 monius `entrypoint.sh` 默认值(`_NET_PORT=9091`、`_WARP_SERVER`、`_WARP_PORT=2408`)吻合,且 `Mon-ius/XTPU/create-cloudflare-warp.sh` 即其注册脚本(bit.ly 短链解析核实)。

### 仓库现状(已实证)

- proxy-pool 当前**只消费** WARP SOCKS5 上游,从不注册:
  - `crates/proxy-core/src/warp/balancer.rs` — `WarpBalancer` 在 healthy 实例间轮询 + 故障冷却
  - `config/settings.example.yaml` + 实时 `get_config` 的 `warp` 段只有 `instances:[{host,port}]`(SOCKS5 上游)与 `optimizer`(占位)
- `warp-1` 容器用 `monius/docker-warp-socks`(docker-compose.yml:57),镜像自带注册+生成 config
- 全仓库 grep:`cloudflareclient`/`wgcf`/`curve25519`/`x25519`/`nacl` **零命中**(`register` 命中均属 `proxy-sub/airport/*`,无关)
- `private_key|peer_public|local_address|wireguard` 仅在 `clash.rs`/`v2ray_json.rs`(**解析**订阅节点),非**生成**
- 崩溃的 `/etc/sing-box/config.json` 不在仓库(9091/NextDNS/`52.80.0.0/16` 均零命中),为外部独立 sing-box
- `warp.optimizer` 配置(`compose_file`/`scan_data_dir`/`state_path`)是**未实现占位**:无 `optimizer` 模块(`proxy-core/lib.rs` 无此 mod),实时 `optimizer.enabled: false`
- proxy-pool 唯一"docker 交互"是 `update_service` 走 Watchtower HTTP,非 docker socket 直连;docker 编排能力从零起

### 可复用范式(proxy-xray)

`proxy-xray` 是 proxy-pool "自动起 N 个外部代理实例"的标准范式,本任务就 `proxy-core/src/warp/` 就地扩展类似分层:`config_gen`(生成 JSON 配置,与 sing-box 同样吃 JSON)、`process`/`orchestrator`(子生命周期)、端口分配、同步共享实例。`proxy-xray/src/config_gen.rs`、`process.rs` 是直接参照。

### 运行环境

- dev 机为 Linux 服务器(100.64.0.2);feasibility 备忘:WireGuard UDP 握手在 Linux 可行(Docker Desktop 不可行,不影响本场景)
- proxy-pool 运行镜像 `debian:trixie-slim`(deploy/Dockerfile),**无 docker CLI** → docker 编排必须用纯 Rust `bollard`(compose 已为 proxy-pool 挂 `/var/run/docker.sock`,docker-compose.yml:30)
- workspace 依赖:`base64 0.22` 已存(proxy-gateway/sub 用);`reqwest 0.12`/`chrono 0.4` 现成;**需新增** `x25519-dalek`、`bollard`

## Confirmed Facts

- 注册 API 契约(权威,已抓取 `Mon-ius/XTPU/create-cloudflare-warp.sh`):`POST https://api.cloudflareclient.com/v0a2025/reg`,Content-Type json,体 `{tos, key(pub b64), referrer}`;响应 `id/token/license/client_id/public_key(=peer)/v4/v6`
- sing-box 字段映射:`local_address=[v4/32, v6/128]`、`private_key`=本地私钥、`peer_public_key`=响应 `public_key`、`reserved`=base64-decode(`client_id`)→3 字节;server `engage.cloudflareclient.com:2408`,mtu 1408
- 官方 sing-box 镜像 `sagernet/sing-box`(`alpine`+`/usr/local/bin/sing-box`,`ENTRYPOINT ["sing-box"]`,cmd `run -c /etc/sing-box/config.json`),最新 `v1.13.15`(经 GitHub 核实;docker hub 国内不可达,服务器待验证)

## Decisions

- **运行时模型**:Docker 容器模式 — proxy-pool(Rust)注册+生成 config+经 docker API 编排 warp-N 容器,WarpBalancer 消费 SOCKS5
- **容器镜像**:官方 `sagernet/sing-box`(用户选),不耦合 monius 的 shell 注册逻辑;移除 compose 静态 warp-1,由 orchestrator 重建
- **规模**:配置驱动,默认 1 实例,架构支持 N(多账号注册 + 端口递增)
- **新增放置**:`proxy-core/src/warp/` 就地扩展(register/account/config_gen/orchestrator),不新建 crate
- **docker 客户端**:`bollard`(纯 Rust unix socket),非 shell-out(proxy-pool 镜像无 docker CLI)
- **向后兼容**:`warp.auto_register.enabled=false` 回退到静态 `warp.instances`(现状行为)
- **配置 DNS/路由**:MVP 生成干净 Cloudflare DoH 默认;用户旧 config 的 NextDNS/`52.80.0.0/16` 自定义路由列 MVP 外

## Requirements

1. **R1 自动注册**:Rust 调 `v0a2025/reg` 注册 WARP 设备(X25519 密钥对),解析并严格校验响应字段;任一字段空 → 失败,不产出账号/config。
2. **R2 账号持久化**:注册成功的 `WarpAccount` 落盘 `deploy/warp/accounts/<id>.json`;重启复用,避免反复注册。
3. **R3 sing-box 配置生成**:`WarpAccount` → 合法 sing-box config.json(wireguard + mixed inbound + direct/dns/block + Cloudflare DoH + 路由 final→Proxy/private→direct),4 字段均正确填入,`reserved` 为 3 字节。
4. **R4 Docker 编排**:`WarpOrchestrator` 用 bollard 按 desired 数量 create/replace/删除带 `managed-by=proxy-pool` 标签的 warp-N 容器(官方 sing-box 镜像 + 挂载 config + 网络 + 重启策略 + NET_ADMIN/ipv6 sysctl)。
5. **R5 生命周期集成**:proxy-server 启动 spawn orchestrator;健康检查(复用 `health.rs`)连续失败达阈值 → re-register + 重建容器;orchestrator 写入与 WarpBalancer 共享的 `Arc<RwLock<Vec<WarpInstance>>>`。
6. **R6 配置 schema**:`warp.auto_register` 段(settings.yaml),默认 `enabled=false`;含 `instances`/`image`/server/mtu/ports/目录/间隔/失败阈值;经 `validate_settings` 校验;`get_config`/`update_config` 自动支持。
7. **R7 compose 迁移**:移除 `deploy/docker-compose.yml` 静态 `warp-1` 块;文档说明迁移(先 down 旧 warp-1)。
8. **R8 可观测**:`mcp warp_status` 扩展展示 account/容器状态(只读)。

## Acceptance Criteria

- [ ] AC1:未开启 `auto_register` 时,proxy-pool 行为与现状完全一致(静态 instances + WarpBalancer),回归零。
- [ ] AC2:开启后,proxy-pool 启动自动注册 WARP 账号、生成 config、起 warp-N 容器;`warp_status` 显示 `healthy_count ≥ 1`,`get_best_proxy`/`check_proxy` 可经 WARP 出口访问外网(cloudflare trace 见 `warp=on`)。
- [ ] AC3:注册 API 返回空/缺失字段时,**不**写出空 config、**不**创建容器(对用户崩溃场景的回归测试钉死)。
- [ ] AC4:proxy-pool 重启复用已持久化账号,**不**重复注册(注册次数可经日志/计数验证)。
- [ ] AC5:健康连续失败达阈值后自动重新注册新账号并重建容器。
- [ ] AC6:`cargo test --workspace --all-targets` 零失败;`cargo clippy --workspace --all-targets -- -D warnings` 零警告;`cargo fmt --check` 通过。
- [ ] AC7:GitHub Actions `docker-build.yml` 构建成功;dev 只读验证(`/api/status`、`warp_status`)显示新 git_hash + WARP healthy(经 CLAUDE.md 工作流,不 SSH)。
- [ ] AC8:可经 `auto_register.enabled=false` + 重建 monius warp-1 回滚到旧方案(文档可循)。

## Out of Scope

- force re-register / 手动重建的 MCP/API **触发器**(仅做只读 `warp_status` 扩展;触发器列后续)
- 用户旧 config 的 NextDNS / `52.80.0.0/16` 自定义路由(后续加 `route_rules` 扩展点)
- 多实例高阶策略(加权/地域路由),仅做均轮询
- `warp.optimizer` 端口扫描优化(仍是占位,不本期实现)
- 给外部独立 sing-box(9091 那台)输出 config(用户已选"proxy-pool 自有出口"而非"仅生成配置")

## Open Questions

无 blocking 项。技术细节见 `design.md`,执行见 `implement.md`。镜像国内可达性(§运维风险)由 `auto_register.image` 可配置缓解,非阻塞。
