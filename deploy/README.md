# AI 小镇分机部署

部署边界固定为：

- 账号机：只运行 `town-service` 的 `account` 模式、账号 PostgreSQL 和 SMTP。
- 游戏机：只运行 `town-service` 的 `game` 模式、游戏 PostgreSQL、Nginx 和公网入口。
- 两台机器不共享数据库、环境文件或 SMTP 凭据。游戏机只通过 `GAME_ACCOUNT_ORIGIN` 调用账号机的 `/api/v1/me`。

先在构建机执行：

```bash
cargo build --locked --release -p town-service
sha256sum target/release/town-service
```

把同一个二进制复制到两台机器，部署前在两端再次计算 SHA-256，确认与构建记录一致。环境文件只从 `.env.example` 复制到 `/etc/blue-orca/` 后由管理员填写，权限必须是 `0600`。

安装 systemd 单元。每台机器只设置本机角色，以下以游戏机为例，账号机将 `role` 设为 `account`。预先创建本机专属数据库，配置 `/etc/blue-orca/town-${role}.env`。健康检查需要 curl 和 python3。

```bash
role=game
id blueorca >/dev/null || useradd --system --home /var/lib/blue-orca --create-home --shell /usr/sbin/nologin blueorca
install -d -m 0755 /opt/blue-orca /etc/blue-orca
install -m 0755 town-service /opt/blue-orca/town-service
install -m 0755 deploy/*.sh /opt/blue-orca/
install -m 0644 "deploy/systemd/town-$role.service" deploy/systemd/town-backup@.* /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now "town-$role"
```

正式启用前依次检查：

1. `bash deploy/healthcheck.sh http://127.0.0.1:9370/healthz account` 或 `bash deploy/healthcheck.sh http://127.0.0.1:9372/healthz game`。
2. 账号机执行 `town-service --check-smtp`。
3. 游戏机执行 `nginx -t`，确认 35757 的 HTTPS 证书、私有隧道和账号接口转发。
4. 用新构建的 SHA-256、数据库迁移版本和健康检查结果建立发布记录。
5. 先备份，再执行服务重启；失败时停止服务并恢复对应数据库备份，不把账号库恢复到游戏机。

## 备份与回滚

为 `/etc/blue-orca/backup-${role}.env` 单独配置 libpq，权限 0600。使用 `PGSERVICE` 和 `PGSERVICEFILE`，或以下变量（游戏机示例）。`PGPASSFILE` 由 blueorca 持有、模式 0600，仅放本机数据库的凭据。

```ini
PGHOST=127.0.0.1
PGPORT=5432
PGUSER=game_user
PGDATABASE=blue_orca_game
PGPASSFILE=/etc/blue-orca/game.pgpass
BACKUP_RETENTION_DAYS=14
```

```bash
systemctl start "town-backup@$role.service"
systemctl enable --now "town-backup@$role.timer"
systemctl list-timers "town-backup@$role.timer"
```

每天本机时间 03:00 后十分钟内执行，停机错过时补跑。备份及校验文件放在 `/var/lib/blue-orca/backups/$role`。升级前停业务写入，手动运行一次备份并保留旧二进制、环境文件和版本号。先验证备份可在另一空库恢复，再更新二进制。

回滚时先停本机对应服务，保留当前数据库。使用具有原应用权限的数据库用户，加载本机 libpq 环境，以 UTF-8 创建空库（例 `blue_orca_game_restore_01`）。按下列命令恢复；`DUMP` 是本次升级前的完整备份路径，旁边必须有匹配的 `.sha256`。

```bash
export PGDATABASE=blue_orca_game_restore_01
CONFIRM_RESTORE=RESTORE bash /opt/blue-orca/restore-postgres.sh "$role" "$DUMP"
```

核对输出的迁移版本、居民数及关键数据后，将本机服务和备份配置切换到恢复库，换回对应的旧二进制，启动后复查本机及公网健康、登录和存档。若新版本已产生写入，先对差异做核对与补偿，不直接切换到升级前快照。
