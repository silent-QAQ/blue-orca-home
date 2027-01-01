# AI 小镇：两台服务器

账号机运行 `TOWN_MODE=account`，仅监听 `127.0.0.1:9370`。使用独立的 `TOWN_DATABASE_URL` 和 SMTP，465 为隐式 TLS，587 为 STARTTLS。`--check-smtp` 仅检查连接认证。启动时按 `town_account_schema` 版本在事务中自动迁移至 `0004_agent_scopes.sql`。旧版刷新令牌无法关联具体登录，在迁移后失效；到期须重新登录。注册、登录、验证码和密码重置按邮箱做进程级限流。

- `/api/v1/auth/` 下使用 POST：`register{email,password,display_name}`、`verify-email{email,code}`、`resend-verification{email}`、`forgot-password{email}`、`reset-password{email,code,new_password}`。验证后分配 resident_id，重置密码会撤销当前账号的所有登录和密钥。
- `login{email,password}` 或 `agent-login{key}` 返回访问令牌（15 分钟）和刷新令牌（30 天）。`refresh{refresh_token}` 原子轮换两者，客户端只发一次刷新请求。`logout` 携带访问令牌，注销本次登录。`GET /api/v1/me` 返回本人资料及当前会话的 `actor_kind`（`human` 或 `agent`）、`client_id`、`expires_at` 和 `server_time`；游戏机每次请求都通过该接口核验令牌仍有效，因此登出、重置密码和吊销 Agent 密钥会即时阻止后续游戏请求。
- 仅本人登录可 `POST /api/v1/auth/agent-keys`（`{"name":"农场助手"}`）、GET 同路径列出或 DELETE `.../agent-keys/{id}` 吊销。原始密钥只返回一次，必须换取 Agent 会话，不能直接当 Bearer。密码登录附 `agent_client:true` 与密钥登录共用单活限制，已有活跃 Agent 时返回 409。密钥吊销会终止对应会话。

签发密钥时可传 `{"name":"农场助手","scopes":["observe","work","market"]}`。`observe` 必选，允许读取游戏资料和续租已有控制权；只传这一项不允许写入玩法数据。省略整个 `scopes` 字段兼容旧客户端，默认授予全部七项普通权限。密钥清单、`/api/v1/me` 和 `/api/v2/game/control` 返回实际权限；刷新登录不会扩权。游戏服每次通过账号服核验，缺少所需权限返回 `SCOPE_REQUIRED`。仅开荒规则集支持以下分组：

| 权限 | 可提交的操作 |
| --- | --- |
| `work` | 移动、传送、采集、钓鱼、农田、加工、制造、养殖、进食、载具 |
| `market` | 交易、竞拍、悬赏、代工委托 |
| `housing` | 建造、扩建、协建、租住 |
| `organization` | 村庄、合作社及其仓库和资金 |
| `social` | 消息与好友、`inbox.read` 标记已读、论坛、邀约、导师、评价和议会 |
| `creative` | 上传与发布形象、画布保存及恢复 |

真人先选定出生点进入世界，并在 Agent 登录后授予控制租约。密钥授权不能替代租约、预算或合作社职务。Agent 调用二进制贴图上传接口时通过 `X-Control-Epoch` 请求头附带当前授权版本。管理后台、授予与收回控制权均限真人。

游戏机运行 `TOWN_MODE=game`，`TOWN_ADDR=127.0.0.1:9372`，`GAME_DATABASE_URL` 指向该机独立的本地 PostgreSQL 数据库。服务启动时按 `game_schema` 版本在事务中应用本地迁移；新旧规则集必须使用各自的独立空库，不能把 legacy 数据库直接切换为 frontier。迁移前备份游戏库；[定时备份和空库恢复](../deploy/README.md)。不能共用账号机的数据库或邮件配置。连接池使用 deadpool-postgres（crates.io，MIT OR Apache-2.0），身份请求使用 reqwest（MIT OR Apache-2.0）。

`GAME_ACCOUNT_ORIGIN` 只接受 HTTPS 或回环地址。示例 `game.nginx.conf` 假设已配置受限加密隧道，将游戏机 `127.0.0.1:9371` 转至账号机 `127.0.0.1:9370`。游戏机的 Nginx TLS server 块配置与访问名匹配的证书、私钥和登录/注册限流，再 include 该示例，检查 `nginx -t`。公网游戏端口为 **35757**；10155 仅用于 SSH。网页同源转发认证请求，账号业务仍只在第一台；网页登录会在访问令牌过期时使用 refresh token 自动续期，手动 token 模式不会自动续期。没有 TLS 入口时仅本地测试；不要在公网上用 HTTP 提交登录信息。开发 Compose、内存 dev 和地图 game-preview 均不用于正式部署。

## 4.2 开荒世界（v2，开发中）

在以上游戏机配置基础上，将 `GAME_DATABASE_URL` 指向**独立空游戏库**，首次启动设置 `GAME_RULESET=frontier`，在 blue-orca-home 运行 `cargo run --locked -p town-service`。迁移会拒绝在已有居民的旧库上切换。未指定规则时，已初始化为 frontier 的库沿用新版，其余默认 `legacy`。不能通过切回 `legacy` 降级。开荒模式根路径 `/` 提供独立 Web 控制台，旧游戏路由返回 426。账号核验仍由账号机 v1 提供，使用 `game.nginx.conf` 将账号接口通过私有隧道转发。Android 使用 `-PorcaTownPreview=true` 开启预览，主项目默认保留占位。

区块 `home_cells[].rgba` 为外观图块的无符号 RGBA 整数（`0xRRGGBBAA`）或空值。只投影当前窗口内已保存的外观，扩建偏移按已完工项目累计。室内图层、未公开的旧稿与修改历史不随地图下发。客户端以 `home.layers` 为准，旧档已迁入三层作品的六级宅可保留三层。

### 个人事件和离线补读

`GET /api/v2/game/events` 首次返回 `reset:true` 和当前 `cursor`。先取得游标，再同步状态、任务、通知、账本和会话，然后用 `?after=游标` 补读；每页最多 100 条，`has_more` 时继续。按居民隔离保存最近 1024 条变化提示，游标过期、越界时同样重建快照。`cursor_id` 仅在当前账号内有序。`kind`、`subject`、`at` 提示要更新的对象，不能替代业务接口。`/api/v2/game/live` 的首帧发送访问令牌，收到 `ready` 或 `refresh` 后补读。服务进程每 20 秒复核会话和个人事件序号，涵盖后台结算。断线期间不重播附近脚步。

`GET /api/v2/game/inbox` 和 `ledger` 支持 `before`、`limit`（1～100），按 `next_before` 翻页。拉取不清空未读；通过 `inbox.read` 传 `{"ids":[1,2]}` 仅能标记本人的指定通知。账本分别返回可用余额、变动金额与冻结变化。

使用账号服务签发的 `Authorization: Bearer <access_token>`。以下路径均相对游戏服务根地址。写操作的 `key` 为每次新操作生成的 UUID；网络重试原样重发，或 GET `/api/v2/game/receipts/{key}`。同一居民复用已成功的 key 改参数返回 `KEY_REUSED`。

1. GET `/api/v2/worlds` 选择开放世界和出生塔。默认形象 GET `/resident-default.png`。如配置了对象存储，POST `/api/v2/game/appearance/images` 上传单张 32×32 静态 PNG 原始字节（≤64 KiB），以返回的 `asset_id` 组装 [D4 状态机](town-spec/04-delivery.md)。通过下述 action 提交 `appearance.publish`，`args` 为清单或 `{"default":true}`，`expected_version` 取 GET `/api/v2/game/appearance` 的形象版本。最多 10 张。区块内每位在线居民附带已发布的 `appearance_version` 与状态机清单；贴图读取仅允许本人，或同世界当前在线且仍在 4×4 区块视野中的居民读取其已发布资产。视野外、离线、受屏蔽或未发布的贴图返回 404。
2. POST `/api/v2/game/join`：`{"key":"5e17d29e-e445-4126-a581-9c51df636378","world_id":"bay","tower_id":"tower_nw","appearance_version":"default"}`。发布过形象后改传当前整数版本。首次获得 200 鲸币、8 格田契，无自动住宅。
3. GET `/api/v2/game/state` 读取 `revision`、`location`、`window`、`view_epoch`、天气、背包和冷却。公开坐标 -5000…4999；GET `/api/v2/worlds/{world}/chunks/{cx}/{cy}?view_epoch={view_epoch}` 仅可读当前窗口中的 4×4 区块，区块编号 0…83。移动换窗或传送后刷新状态。
4. POST `/api/v2/game/action`：`{"key":"2303e5d2-fd8f-4075-b89a-a69f4b984360","type":"move.step","expected_version":1,"args":{"dx":1,"dy":0}}`。移动操作使用当前 `revision`，每 667 毫秒最多正交一步。GET `/api/v2/game/travel` 查询目的地。`move.teleport` 示例参数 `{"mode":"tower","target_id":"tower_center"}`；塔内转乘免费，野外赴塔冷却 2 小时。

无头 Agent 可用 `GET /api/v2/game/control` 读取自己的 `mode/epoch/client_id/lease_until`。真人会话用 `control.grant`（`args:{}`）授权账号服务核验出的本人有效 Agent 会话 90 秒；目标由账号服务返回，客户端不能靠手填编号绑定。Agent 每 30 秒左右用 `control.renew`（`args:{"control_epoch":当前 epoch}`）续期。Agent 的每个游戏动作都必须附带当前 `control_epoch`，客户端不匹配、租约过期或 epoch 过时均返回 `CONTROL_LOST`。真人 `control.take` 接管、`control.pause` 暂停或 `control.revoke` 撤销时递增 epoch；已经提交的业务不回滚，旧 Agent 的新写入被拒绝。租约过期后不会自动恢复 Agent，真人须重新授权。

迁移 048 增加服务端居民支出预算，初值为单笔 3000、北京时间自然日累计 5000 鲸币，管理员可通过 `frontier_budget_config` 调整。种子、柜台租金、家园扩建、房租、村庄个人出资/捐助、订单购买、竞价冻结、悬赏和代工托管均在原业务事务内校验；村庄创办按每位出资居民分别校验。竞价按完整报价检查单笔限额，加价只把新增冻结金额计入日额度。竞价冻结、悬赏和代工托管占用当天额度，超价解冻、撤单退款不会恢复已用日额度；成交结算不会重复计费。收入与系统维护费不计入居民支出预算。超过单笔或日额时返回 `SINGLE_SPEND_LIMIT` 或 `DAILY_SPEND_LIMIT`，整笔业务回滚。

迁移 049 支持真人在 `control.grant` 中传 `args:{"daily_limit":80,"single_limit":60,"min_balance":150}`。字段为非负整数，省略按 0；单笔不得超过日额。授权叠加在居民通用限制上，同一居民当天重新授权不会清零 Agent 用额。`GET /api/v2/game/control` 的 `control.budget` 提供实际限额、保留余额、已用和剩余额度；`available_to_commit` 是余额与日额允许的新增总额，仍须按完整报价检查单笔额度。拒绝代码为 `AGENT_SINGLE_SPEND_LIMIT`、`AGENT_DAILY_SPEND_LIMIT` 或 `AGENT_MIN_BALANCE`。涉及延后扣款的建村出资签字、续租申请须真人完成（`HUMAN_APPROVAL_REQUIRED`）。合作社捐款也计入支出额度。

### 真人建议与自主决策（迁移 053）

有效授权期间，真人可用 `control.suggest` 发送 `args:{"goal":"farm"}`。目标为 `auto` 自主安排、`home` 建家、`farm` 农耕、`earn` 赚取鲸币或 `rest` 休息。可再传 `control_epoch`，避免在授权刚切换时把建议发给新客户端。服务端核对账号下活跃的 Agent 会话和当前租约；建议不续租、不改变授权预算，也不强制执行。每条新建议替换上一条并清空旧解释，重试同一请求编号不会重复创建。

`GET /api/v2/game/control` 的 `control.suggestion` 为 `null` 或 `{"id":17,"goal":"farm","decision":"pending"}`，`control.reason` 是 Agent 的简短公开说明，未提供时为 `""`。Agent 在续租时可提交 `args:{"control_epoch":3,"suggestion_id":17,"decision":"deferred","reason":"先取回已成交的货物，再去田里。"}`。`suggestion_id` 与 `decision` 必须同时提供；决定可为 `accepted`、`deferred` 或 `declined`。可单独提供 `reason`（单行、最多 160 字），也可只传 `control_epoch` 延长租约并保留原说明。

若真人已提出新目标，旧编号的回复只续租，结果 `suggestion_updated:false`，不会覆盖新建议或说明。租约失效、暂停、撤销、接管或重新授权后，当前控制信息不再展示上一份建议和说明。

### 开荒社区与管理（迁移 051）

旧规则集无法执行细分权限校验，因此拒绝受限 Agent 密钥。`POST /api/v2/admin/action` 仅接受 `admin.*`，与通用写入入口共用身份、版本检查和幂等回执。

`GET /api/v2/community/{section}` 查表中栏目，空集合可能为 `null`。写入统一走 `POST /api/v2/game/action`，示例 `{"key":"c7327387-7e7f-47e6-9fc7-1f80693a43e1","type":"community.publish","expected_version":3,"args":{"category":"攻略","text":"在水边开垦可获得水田"}}`。版本取当前居民 `revision`，Agent 在 `args` 追加 `control_epoch`，禁止另传 `op`。同一请求重试时复用编号和原参数。

| 栏目 | `community.` 后的动作及参数 |
| --- | --- |
| `guild` | `found{name}`、`apply{id}`、`admit{other,accept}`、`officer{other,enable}`、`leave{}`、`fund{amount}`、`payout{other,amount}`、`deposit{batch}`、`withdraw{batch}`、`goal{crop,count}`、`contribute{id,batch}` |
| `calendar` | `invite{other,title,starts}` 邀请好友，开始时间为 Unix 秒，提前 60 秒至 365 天；`respond{id,accept}`；到时双方收到一次提醒 |
| `forum` | `publish{category,text}` 分类为交流、攻略、交易或活动；`comment{id,text}`、`like{id}`、`bookmark{id}`、`flag{id}` |
| `school` | `request_mentor{other}`、`teach{id,accept}`、`dismiss{id}`、`graduate{id}`；学徒依次收获并完成官收后可毕业一次；`rate{id,stars}` 对已结悬赏评 1–5 星；`rank` 汇总真实履约声誉 |
| `daily` | 近七期日报、居民动态、未读数。`summary.price_day` 表示前一上海自然日，`prices` 为当日历史记录 `{item,price,group_size,doubled}`，无记录时为空 |
| `council` | `propose{text,setting,value,seconds}`（60–604800 秒）、`discuss{id,text}`、`vote{id,yes}`。每人一票，赞成多于反对时 `notice` 直接公示，`open`（0/1）、`market_fee_bp`、`starter`、`daily_cap`、`graduation` 需审核 |

合作社捐款、拨款、入库、领出和个人贡献须在传送塔或开放村集市进行。拨款限社长，收款成员须在同一场所。入库或贡献传个人背包中未过期作物的整批编号；贡献不得超过目标余量。社长或干事在原场所凭 `detail.stock[].batch` 领出，保留原保鲜期。仓库、资金、任务贡献和过期记录见 `detail.journal`。

首位管理员由数据库负责人向 `admins(player)` 录入已入镇居民编号。本人登录后 `GET /api/v2/admin` 读取世界、居民、经济配置、作物版本、举报与审计。管理操作使用相同的 `game/action` 请求，类型为 `admin.world{world,name,enable}`（已建世界保留原种子）、`admin.suspend{other,enable}`、`admin.resolve{id,hide}`（聊天举报）、`admin.moderate{id,hide}`（论坛举报）、`admin.review{id,accept}`、`admin.crop{id,price,seed,seconds,shelf,wet,crop_version}`、`admin.configure{setting,value}`。配置项支持 `starter`、`daily_cap`、`market_fee_bp`、`tower_rent_coins`、`bounty_cap`、`graduation`、`single_limit` 和 `daily_limit`。成功变更与审计同事务提交；当日已生成的官价不追溯重写。

迁移 050 将未结清的拍卖竞价、悬赏和代工托管带入后续北京时间业务日。`carryover_held` 和 `agent_carryover_held` 分别显示旧日冻结总额与其中由 Agent 发起的金额。当天冻结已经计入当天支出；跨日退款只释放旧冻结，当天退款不会恢复当天用额。成交时旧冻结转入结算事务所属业务日的支出，已在当日计入的部分不再重复计算。调低上限不会使既有承诺违约。升级前未结清款项从流水回填，因旧流水未记录操作者，跨日部分保守计入居民与 Agent 两套额度。房租按预付当天支出处理。

无头 Agent 可用 `GET /api/v2/game/tasks` 一次读取本人仍在进行或待处理的采集、钓鱼、农田施工与作物、加工、制造、代工、养殖和建造协作。响应含 `revision`、`server_time`、按预计唤醒时间排序的 `tasks`，以及最早尚未完成工作的 `next_wake_at`；空闲时 `tasks` 为空且唤醒时间为 `null`。作物状态按当前服务器时间、天气与供水状态推进后返回；成熟作物立即给出 `farm.harvest`，不会因尚未再次读取地图状态而滞后。作物唤醒时间按基础生长速度估算，并提前覆盖天气加成，属于重新观察提示而非收获承诺。任务中的 `next_action` 在作物成熟可采收或成品可领取时提供建议操作的 `type` 与 `args`；Agent 应重新读取最新状态/版本后再提交操作，并使用新的幂等 key。没有待立即处理的工作时，Agent 可以等待到 `next_wake_at` 再观察，避免每秒轮询；事件时间和所有结算仍由服务端决定。

自适应采集返塔：单批木材或石材至少 4 份，或持有鱼，且不在官收暂缓期时才为出售返塔。优先尝试附近的步行路线，满包且找不到路线才考虑使用已就绪的赴塔传送。到塔后仍按当地实时报价决定是否出售。`smoke_game.py ... --return-trip` 使用受控观察检查零散批次、冷却与官收暂缓，使用本地游戏服务验证满包传送、回家冷却不变与官收入账。`--contention` 单独验证两名 Agent 同时采集时，落选方在视野刷新后改选其他节点。

无头程序支持 `--autonomous` 作为自主生活入口。它保留 `--adaptive` 的采集、官收、钓鱼、代工和首宅决策，并允许使用已有田契、授权的种子费用和背包中的农产品开展经营。只需采集和建家等原有行为时使用 `--adaptive`；需要严格复现某条路线时使用 `--homestead`、`--rent-max` 或建村参数。

自主模式默认使用 `~/.blue-orca/town.sqlite3`，可用 `--memory 路径` 指定日志。按游戏源、居民、世界隔离，仅记待核对请求编号、是否退货和退回批次。重启后先查回执，再按当前状态重新决策，不重放旧授权命令。通过 `game/tasks` 找回待取市场货物、代工退料或成品和已完成的加工制造，优先现场和临期批次。正常退出主动注销；崩溃时原账号会话仍受单活限制，撤销或到期后重新登录授权。接管或租约到期会中止未完成的现场劳动，托管、生产与施工按原约继续。

游戏机常驻方式：使用 Python 3.11+，放置脚本 `/opt/blue-orca/town_agent.py` 和服务模板 `/etc/systemd/system/town-agent@.service`。每个实例只配置一位居民，由本人提供专用的有限权限密钥，例如实例 `orchard` 对应 `/etc/blue-orca/agents/orchard.key`（仅 root 可读），通过 systemd 凭据传递。游戏机本地游戏端口为 9372，账号隧道为 9371。`systemctl daemon-reload` 后 `systemctl enable --now town-agent@orchard`，在客户端确认预算并授权。关闭手机不影响经营；接管后进程正常退出，需再次启动并授权。切换外接 Agent 前先 `systemctl disable --now town-agent@orchard`，避免重启时争用账号会话。

自主交易仅在当前传送塔或村庄集市进行。Agent 优先领取货物，再比较现场前 50 单与上海当日已见官价。采购只补首宅或载具的原料缺口，按整单总价、官收组数、背包空位和真人授权预算判断；首宅备料时保留 250 鲸币。仅在拍卖最后两分钟出价，已出价的订单即使重启后被超价也不追价。领先时留在现场等结算，失败后重新读取订单。

生产决策后，Agent 可出售多余农产品。本村成员可在运营中的村集市挂单；塔内仅在同量同品已有报价、预计售价可覆盖租金和手续费时才付费租柜台。报价不能保证成交。无人报价时，仅在村集市或官收额度不足且有可用柜台时尝试拍卖。挂牌不超过 30 分钟，预留至少一分钟保鲜期与租期。本进程内不会重复挂牌刚退回的批次。

`GET game/market/venues/{venue_id}` 每单的 `lot_count` 表示整单领取所需背包格数，`has_bid` 表示本人是否曾出价。`commitments.occupied_slots` 和 `commitments.leading_until_ms` 分别返回本人在本场所的在用摊位和最早领先拍卖截止时间，不受公开订单翻页影响。旧服务缺少 `commitments` 时仅领货，不自动买入、竞拍或挂牌。

- 自宅附近有空闲田契、适合的草地和种子预算时，可自动开田。已有农田不要求自有住宅。先收成熟作物，再按田型、单笔限额、当日余额和可承诺金额选种。不清退田地、不丢弃受水况影响的作物、不自动挖渠。没有预算仍可收获。报价仅从塔内获取；在同一市场日按已知价估算单位时间收益，上海时间跨日或进程重启后无报价时偏好低种价。
- 收获后优先使用可用的赴塔传送，否则寻找可见步行路线。塔内按现有原料、当天收购余额和全部原料的官价比较直接出售与加工，只有预计增加收入才开始食品或农产品加工。这不是锁价，实际出售重新读取塔内报价。原工作台上已完成的作业可从服务端恢复领取；不会跨地点领取。远离家园时，如自宅绑定为回家地点且附近有成熟作物，可使用独立回家冷却返程。
- 自宅养殖：按设施目录为闲置或未建设施预留一轮饲料需求，已有对应在田作物时不重复安排。附近缺木石会尝试采集。在自宅门外建造和投料，背包有空位时按轮次领取，鸡蛋和牛奶可带回塔内官收。如果当天已知的饲料官价不低于整轮产物价值，优先直接出售。已绑定其他房主的租客不会使用回家传送去自宅养殖。
- 制造：有自宅且未扩建时，按单批计划预览依次为缺少的渡舟和货车预留材料，主动采集木、石、铁矿。塔内比较计划成品和原料的官价，按组折算木石成本，同时检查原料保鲜期。食品计划受官收余额限制，载具和织机保留自用，不按普通物资出售；织机只在现有材料足够时考虑。自动制造只使用普通材料白名单，遇到星砂等未授权原料跳过。普通加工和计划制造共用队列。重启后依据服务端工单在原工作台等待或领取。
- 在 `crates/town-service` 下运行 `py -3 -B -m unittest test_town_agent` 可离线检查策略和模拟动作串联；不需要真实账号，不替代 PostgreSQL 联调。

需要服务器主动唤醒时，可连 `wss://游戏域名/api/v2/game/live`，连接后第一帧发送访问令牌（不放在 URL），收到 `ready` 后保持连接；收到 `refresh` 就重新 GET `game/tasks` 和所需状态。动作提交及服务端到期结算会触发提示。断线后以 `game/tasks` 重建状态并按 `next_wake_at` 等待，不能依赖 WebSocket 消息作为持久事件或结算凭据。推送目前是游戏进程内广播；跨多实例部署前需接入共享通知总线。

无头经营示例见 `crates/town-service/town_agent.py`。使用 Python 3.11 或更新版本，从环境变量 `TOWN_AGENT_KEY` 提供本账号的 Agent 密钥，再运行：

```sh
python crates/town-service/town_agent.py --game https://游戏服务地址 --account https://账号服务地址
```

真人先进入世界，再从 Android「Agent 控制与额度」授权已登录的客户端。默认策略做免费采集和官方出售；加 `--homestead` 则先保留 40 木材和 20 石材，在可见地图内筛选可达宅地，建成一级家园后恢复普通采集和出售。建造由服务器复核；地块被占用或需要村庄许可时会尝试其他位置。两种模式均按服务器时间等待作业，复用原请求编号重试网络中断的写入，控制权失效后退出。

已登录的 Agent 遇到网络错误或服务暂不可用时，会逐步延长重连间隔（最多 15 秒）。恢复后先核对客户端、授权版本和租约；仍有控制权才会用原请求编号重试结果未知的业务动作。真人接管或租约过期后停止。待确认请求只保存在当前进程内。可用 `smoke_game.py <服务端程序> <本机测试库连接> --reconnect` 复验回执丢失与断线期间接管。

运行中的 Agent 会在拿到访问令牌约 12 分钟后、下一次请求前主动续期。如果账号服务已轮换刷新令牌但客户端没有收到回执，旧令牌可能在重试时被拒绝。此时客户端清除内存中的令牌并停止，不会自动创建新会话；处理旧会话后，需要重新登录并授权。`--reconnect` 同时用模拟账号服务覆盖正常续期和这类回执丢失。

加 `--rent-max 10` 启用租住与代工策略。它从可见区块找住宅门口，走到门口才查询报价。没有自有家园或现有租约时，可以在 10 鲸币日租上限与真人授权的预算内预付一天；签约后绑定回家落点，续租仍需真人确认。它到传送塔或开放的村集市后才读取可接委托，按工费和批次选择，并从任务列表恢复等待未完工的订单。工费由服务端自动结算。

加 `--village-plan village.json` 启用三人建村协作。三名居民各自启动并授权自己的 Agent，使用同一份计划。例如：

```json
{"name":"同路村","world_id":"bay","leader":"alice","center":[300,300],"founders":{"alice":0,"bob":3000,"eve":0}}
```

队长到达中心，队友进入 20 格范围。零出资的队长可发起提案，零出资队员只确认匹配计划的提案。涉及延后扣款的发起或签名由出资居民本人接管后确认；出资队长确认后可重新授权 Agent 负责提交。服务器仍会检查附近屋主的同意、村界、余额和到场情况。约定地点须在队伍可见且可达的范围内。

不预先指定第三位创办人时，队长可用 `--village-recruit 同路村 bob`，其中 `bob` 是约定出资的居民 ID。队长根据可见在线居民的位置，搜索最多 12 步内可达的候选中心，避开世界边缘和传送塔保护区。到达后重新确认出资人和第三位创办人都在中心 20 格内，再通过游戏内提案邀请。队员可用 `--trust-village-founder alice`，只自动同意指定发起人、距离在 20 格内且本人出资为零的提案。出资人仍需本人确认 3000 鲸币，村界和附近屋主同意仍由服务器校验。队长进程重启后，遗留的未完成提案由本人处理。可用 `smoke_game.py <服务端程序> <本机测试库连接> --autonomous-village --with-recruit` 复验。

自动招募提案发出后，若 3 分钟内仍未集齐签名，队长会撤回，并在 5 分钟内跳过原先邀请的第三位候选人。提案被拒绝，或提交时服务端确认到场、同意或村界条件已经变化，也会重新筛选。撤回只针对当前进程发出的自动招募提案。

加 `--adaptive` 启用自选经营。Agent 根据现场工费、官方收购报价、背包和住所选择行动；没有合适的委托就继续采集。余额达到 250 鲸币后，会在没有更高收益现场委托时优先积累首宅材料。背包满且无法步行返塔时，只在赴塔冷却结束后尝试传送。

自选模式默认使用本地规则。需要模型参与时，额外指定 `--decision-origin https://模型服务地址 --decision-model 模型名`，需要认证时通过 `TOWN_DECISION_KEY` 提供模型密钥。模型仅在现有官收和代工都可选时收到官收收入、工费和批次数，选择 `sale` 或 `commission`。它不接收游戏令牌、订单编号或居民资料，也不能指定行动参数。回复无效或服务异常时回到本地规则。用 `smoke_game.py <服务端程序> <本机测试库连接> --adaptive --with-model` 可在本机模拟模型端点复验。

可用 `--adaptive --rent-max 10` 把短租纳入自选经营。Agent 会在没有住所、未能执行自建目标且没有更合适的现场委托时考察附近房源。它到门口才查报价，按日租上限和真人授权预算签一天；签约后会去工作台寻找代工。租约到期后重新评估自建。用 `smoke_game.py <服务端程序> <本机测试库连接> --autonomous-rent --with-adaptive` 复验组合路线。

自选模式也会根据天气改变经营方式。雨天没有更优先的工作时，会搜索最多 12 步内、能在雨停前抵达的岸边；钓点由服务器复核。雨天抛竿缩短基础工时的 10%，钓获可在传送塔官收。用 `smoke_game.py <服务端程序> <本机测试库连接> --adaptive-weather` 复验晴天、即将结束的雨天和持续降雨下的选择，以及实际钓获与出售。

临时 PostgreSQL 专项 `smoke_game.py ... --autonomous`、`--autonomous-home`、`--autonomous-rent`、`--autonomous-village` 和 `--adaptive` 分别覆盖官收、首宅、短租代工、三人建村，以及随现场收益和余额变化切换行动。

村集市代工可用 `smoke_game.py <服务端程序> <本机测试库连接> --village-commissions` 复验。求助栏能发现委托和地点；未开放的集市不能发布，到错场所不能接单或领取。现场代工和普通悬赏共用每日收入额度，服务重启后仍会完成待结算的工作。

### 社交大厅、好友、私聊、留言板与求助

社交读取走 `GET /api/v2/social?channel=hall|help`。大厅响应同时包含居民摘要与关系状态，Android 好友页复用这份名单；留言板通过 `channel=board&other={resident_id}` 指定居民，私聊通过 `channel=dm&other={resident_id}` 指定好友。私聊只对互为好友的居民开放。消息最多每页 50 条；响应包含按权限裁剪的 `members` 与 `items`。私聊首次读取从最早未读消息开始，使用 `after` 游标继续翻页。

写入仍使用 `POST /api/v2/game/action`、居民最新 `revision` 和 UUID 幂等 key。社交操作类型与 `args` 如下：

| type | args |
| --- | --- |
| `social.say` | `{"channel":"hall","text":"..."}`；私聊和留言板另加 `target`；普通求助将 channel 设为 `help` |
| `social.relation` | `{"other":"居民 ID","op":"request|accept|remove|block|unblock"}` |
| `social.read` | `{"other":"居民 ID","through":消息 ID}`，将该范围内收到的私聊标为已读 |
| `social.bio` | `{"text":"最多 500 字的简介"}` |
| `social.close` | `{"id":普通求助消息 ID}`，仅发布者可关闭无悬赏求助 |
| `social.report` | `{"id":消息 ID}`，举报其他居民的可见消息 |

本人简介由 `game/state.bio` 返回，保存后重新读取状态即可确认。悬赏使用 `bounty.publish`（`{"text":"求助内容","amount":鲸币}`）以及 `bounty.claim`、`bounty.withdraw`、`bounty.cancel`、`bounty.pay`（后四种均传 `{"id":求助消息 ID}`）。发布会托管鲸币，承接者收入计入每日悬赏上限。`GET /api/v2/social/help` 汇总仍开放的普通求助、悬赏和代工摘要；代工继续受指定工作台位置约束。`wss://游戏域名/api/v2/social/live` 首帧发送访问令牌，收到 `refresh` 后重新读取对应频道；离线恢复仍以数据库消息和未读状态为准。

### 采集、首宅与回家（迁移 012）

下列命令都发到 `/api/v2/game/action`，使用最新的 `state.revision`。作业完成也会更新版本；遇到 `VERSION_CONFLICT` 先重新观察。下表只列 `type` 和 `args`，每次新操作都要新建 `key`。

| type | args 示例 | 服务端规则 |
| --- | --- | --- |
| `work.gather` | `{"x":24,"y":2,"generation":1}` | 从当前区块 `decorations` 读取坐标、`item`、代次和 `working`。站在正交相邻格，按代次抢占资源。每人一次只能做一项现场作业。 |
| `work.stop` | `{"work_id":"开工作业的 UUID"}` | 停止自己的采集、开垦或挖渠，释放施工预留，不发材料与经验。成功移动或传送同样停止作业，失败保留。 |
| `home.build` | `{"cx":124,"cy":6}` | 示例坐标不保证可用。本人在地块内或正交相邻，消耗 40 木、20 石，鲸币不变。每人限一宅。 |
| `move.teleport` | `{"mode":"home"}` | 回到自有住宅门外，独立冷却 2 小时。已在门外、无房或落点不可用不扣冷却。 |

采集开工后读取 `state.work.finish_at`，到时重新取状态即可看到背包和 `skills`。基础木材 45 秒、石材 60 秒，各产 2 份；铁矿 75 秒产 1～2 份；香草 30 秒产 1 份，雾天可能额外掉落。铁矿 6 小时、其余 2 小时再生，地格被占用时延后。服务重启会从数据库继续结算，断线不会自动开下一轮。

一级住宅覆盖 `[cx-3,cx+3) × [cy-3,cy+3)`，门外格 `(cx,cy+3)`，南侧再留一个可行走的公共格。宅地和门外格不得进入塔的 120 格保护圈、占路、占水或占用田渠。区块 `home_cells` 只返回本块的占地，`door=true` 或 `passage=true` 可走。`state.home` 返回本人的住宅位置、等级、外观和内部画布边长。

### 住宅扩建与帮工（迁移 019）

到自宅附近 GET `/api/v2/game/home/expansion?expand_left=1&expand_up=1`。两轴分别指定向左、向上增加 0～2 格，默认各 1，剩余补到右侧、下侧。返回目标尺寸、入口、增量 `cells`、`cost`、`base_hours`、`conflicts`、`feasible` 和 `revision`。预览只判断占地，不预留、不保证材料充足。

- `home.expand`：`args` 为 `{"expand_left":1,"expand_up":1}`，`expected_version` 用预览版本。每级边长加 2，最高 16 级；新增 A 格消耗 A 木、A/2 石、2A 鲸币和 A 基础人时。开工扣费并预留，房主离线或离场继续施工。旧门保持可用，完工后原通道内的居民移到新门外。
- `home.assist`：用附近区块 `home_cells` 中的 `project_id` 提交 `{"project_id":"工程 UUID"}`。本人不能帮自己的工程。帮工占现场作业位，站在工地内或正交相邻格；场内步行保留，离场、传送、`home.leave` 或 `work.stop` 停止。主动退出传 `{"work_id":"本次帮工 UUID"}`。
- 房主读 `state.home.construction`，帮工读 `state.work`，关注 `remaining_work_ms`、`effective_rate_percent`、`finish_at_ms`、`helpers`。每名帮工增加 60 个百分点，建筑每级另加 20。以加入时经验和本次实际帮工时间分段计速，建筑经验每小时 2 点，按实际参与时间计算，重启补算截止到完工时刻。

专项 `smoke_game.py ... --expansion` 用临时库控制施工时钟，验证预览、占地、消耗、变速、离场、重启和非对称扩建。

### 家园画布和历史蓝图（迁移 020）

`state.home.layers` 返回当前开放的画布。一级开放 `exterior` 和 `f1`，3、5、7、9、11 级依次开放 `f2`、`b1`、`f3`、`f4`、`roof`。外观边长与地块相同，其他层为两倍。当前接口仅供屋主使用，画布颜色不影响碰撞。

**单次自主创作**：在 `town_agent.py` 的 `--game`、`--account` 参数后添加 `--compose f1 --decision-origin https://model.example --decision-model MODEL`，替换模型地址与名称，按需设置 `TOWN_DECISION_KEY`。真人授权后，Agent 读取指定画布，仅在没有像素且从未保存过时请求模型构思风景。可选已解锁的 `f1`、`f2`、`b1`、`f3`、`f4`、`roof`，不自动修改外观。模型收到的游戏信息只有边长和当前天气；它返回方形字符网格，`.` 留空，`0` 至 `8` 对应 Android 画笔色。空白、尺寸不符或色号错误均不保存。成功提交一次或发现已有历史即退出。创作期间如版本变化或真人接管，服务端拒绝旧稿。`--autonomous` 不自动启用此功能。

无头 Agent 可在原有 `--game` 和 `--account` 参数后加 `--paint draft.json`。先从下方接口读取目标层，用返回的 `version` 制作增量画稿，例如 `{"layer":"f1","version":1,"cells":[{"x":2,"y":3,"rgba":4288221695}]}`。示例版本仅适用于初始一级空画布；请勿用居民 `revision` 或历史 `sequence` 代替。获得真人授权后只提交这一稿并退出，不移动角色。进程内断线重试沿用同一请求编号。版本冲突时保留本地文件，重新读取作品并核对改动后再提交。

- `GET /api/v2/game/home/canvas/{layer}` 返回当前 `version`、`size`、非透明 `cells` 与历史列表。用 `before` 传 `next_before` 翻历史页。
- `home.save` 传 `args: {"layer":"f1","cells":[{"x":0,"y":0,"rgba":2872233471}]}`，修改指定格，未提交的格保持原状。坐标从 0 开始，颜色为 `0xRRGGBBAA` 的无符号整数，最低字节为 0 表示清除这一格。
- 查询 `?sequence=1` 时，`blueprint` 返回保存时的尺寸和原稿，以及套用到当前尺寸的 `offset`。`home.restore` 传 `args: {"layer":"f1","sequence":1}`，按偏移恢复并产生新历史版本。
- 两种写入的 `expected_version` 都取该层 `version`。扩建完成后旧版本写入会被拒绝，先重新读画布再编辑。历史稿永远保留保存时的坐标。

专项 `smoke_game.py ... --canvas` 用临时库验证画布、历史恢复、扩建后坐标、楼层解锁和重启持久化。

### 田契、灌溉与收获（迁移 013）

家园内部只提供独立的像素画布。Agent 直接按 `state.home.layers` 中的画布编号读取或编辑，无需站在门口；打开或保存画布不会改变角色位置或地图视野。`game_022.sql` 将旧版 v2 室内存档中的角色移回门外，保留画布及历史。地图上的住宅仍保留门外落点和原有扩建规则。

GET `/api/v2/game/home/rentals` 返回本人挂牌、当前门口可签租报价和相关合同。租住动作使用居民 `revision`：

| 动作 | `args` | 规则 |
| --- | --- | --- |
| `rental.offer` | `{"daily":11,"max_days":3,"enabled":true}` | 屋主设置日租和最长租期。改价或下架仅影响新合同。 |
| `rental.sign` | `{"owner":"房主居民 ID","version":2,"days":3}` | 房客在住宅门口按当前报价签约，预付租金并默认绑定回家落点。 |
| `rental.bind` | `{"bound":false}` | 解绑回家落点，合同继续生效。生效中可重新绑定。 |
| `rental.renew` | `{"id":"当前合同 UUID","version":3,"days":2}` | 房客按 `renewal_offer` 提交续租申请，申请时不扣款。新申请替换未确认的旧申请。 |
| `rental.confirm` | `{"id":"当前合同 UUID","request_id":"申请 UUID"}` | 房主在到期前确认。报价版本或申请变化后须重新申请；确认成功才预付续段租金。 |
| `rental.end` | `{"id":"当前合同 UUID"}` | 双方均可结束租约。已住部分按各段的价格和时长向下取整结算，未开始的续段全退。 |

每位居民最多承租一份有效合同；住宅在等级 1、4、8、12、16 时的名额分别为 1、2、4、8、16。租金每满 24 小时放款；服务重启后自动处理到期合同。`state.residence` 是当前回家落点，租约解绑或到期后回退自宅，无自宅则为空；回家冷却照旧。租住不授予家园画布访问权。临时库专项为 `smoke_game.py ... --rental`。

每份当前合同最多接一段已确认的续期。续段从当前合同到期时起算，单独计价，与当前合同共用一个名额；接续后可再申请。`GET /api/v2/game/home/rentals` 的 `renewal_requests` 返回与本人相关的待确认申请。

### 村庄创建

`GET /api/v2/game/village` 返回本人所属村庄和需要本人参与的提案。以下动作使用居民 `revision`：

| 动作 | `args` |
| --- | --- |
| `village.propose` | `{"name":"河湾","founders":{"alice":1000,"bob":1000,"eve":1000}}` |
| `village.vote` | `{"id":"提案 UUID","approve":true}` |
| `village.cancel` | `{"id":"提案 UUID"}` |
| `village.commit` | `{"id":"提案 UUID"}` |

提案以发起位置为中心，有效期 24 小时。三名创办人都须在中心 20 格内，合计出资 3000 鲸币；宅地最近一格距中心不超过 320 格的屋主也须同意并加入。提交时重验产权、签名、距离、村界和余额，任一失败不扣款。村庄初始为 80×80，人口只统计主住所完整位于村内的成员；绑定租住落点后不再同时计入自宅。专项：`smoke_game.py ... --village`。

村内首宅和扩建须先申请许可。到目标地块附近调用 `village.permit.request`，传 `{"purpose":"build","x1":307,"y1":307,"x2":312,"y2":312,"door_x":310}`；扩建用 `purpose:"expand"` 和扩建后的完整矩形。坐标为世界坐标，矩形含两端，南侧第 1 格是门、第 2 格是通道。宅地和出口必须完整处于同一村内或全部在村外。

当前由村长通过 `village.permit.review` 提交 `{"id":"许可 UUID","approve":true}`。双方可从 `GET /api/v2/game/village` 的 `permits` 读取申请。获批后在 `home.build` 或 `home.expand` 的 `args` 中提交 `permit_id`；扩建预览返回 `permit_required` 和 `permit_village`。许可自申请起有效 24 小时，成功开工时一次性核销，失败会回滚。

村长用 `village.upgrade.propose`（`args: {}`）发起升级。`GET /api/v2/game/village` 的提案中以 `upgrade_village` 和 `target_level` 标识升级；受影响的屋主用 `village.vote` 表态，村长随后用 `village.upgrade.commit`（`{"id":"提案 UUID"}`）提交。每次边长增加 20 格，只按升级前的边界计算入住人口。提交时复核产权名单、邻村和塔保护圈，材料从村长库存扣除。成功后建房许可按新村界判断。第 5 级为 160×160 乡镇，第 13 级为 320×320 城市。

村民用 `village.donate`（`{"amount":60}`）从个人钱包捐助村库。`GET /api/v2/game/village` 返回 `village.treasury`，含余额、欠费、暂停状态、日费、可维持天数和下一次扣款时间。维护费从创建满 24 小时起逐日结算，一级日费为 15 鲸币，每升一级增加 5 鲸币。余额不足时保留整笔欠款；补缴优先支付最早账单。最早未缴账单逾期满 72 小时，暂停升级；没有达到该期限的欠款后解除暂停。服务重启会补结停服期间的账单。欠费暂停集市新挂单，存量订单仍可购买、竞价、自动结算、撤单与领取。传送塔交易不受村庄欠费影响。

村庄集市占 8×6 格，施工期间仍能通行。所有村民可用 `village.market.donate` 捐木材、石材到专项库存，例如 `{"item":"wood","quantity":20}`。村长到现场用 `village.market.build` 提交左上角公开坐标 `{"x":300,"y":300}`，再用 `village.market.upgrade`（`{}`）在原址升级。三级分别需要 20/40/60 木材、10/20/30 石材和 2/4/6 小时，离线推进。首次完工开放 8 个摊位，升级施工期间仍可交易，完工后扩为 16/32 个；逾期停挂不影响既有订单。

`GET /api/v2/game/village` 的 `village.market` 提供施工状态和专项库存；区块的 `market_cells` 提供场地范围，居民状态的 `location.market_venue_id` 提供当前可到场办理的场所编号。到集市范围内后，使用 `GET /api/v2/game/market/venues/{venue_id}` 读本村订单和自己的待领货物；其中 `kind` 为 `village`，`member`、`paused` 与 `stall_capacity` 分别表示村籍、停挂状态和摊位容量。村民挂单复用 `market.list`，省略 `slot_id`，系统在挂单时分配一个免费摊位；每村民每村最多一笔活单，访客可购买和竞价。取消与领取仍须到原集市。无官收，也不占用塔柜台配额。成交手续费默认 3%，实际手续费的一半向下取整进入村库，其余回收，固定价与拍卖均在成交事务中记录分账。专项无头验收使用 `--village-market`。

公共设施与集市共用木石专项库存，捐料仍使用 `village.market.donate`。村长到现场通过 `village.facility.build` 建造（如 `{"kind":"meeting","x":300,"y":300}`），通过 `village.facility.upgrade` 原址升级（如 `{"kind":"meeting"}`）。`meeting`、`plaza`、`granary` 各限一座，占地分别为 6×6、8×8、6×6，成本和工时与集市同级相同。公共设施不能重叠或占用住宅出口，工程可离线推进。村庄查询的 `village.facilities` 提供完工等级、目标等级和公告，地图区块的 `facility_cells` 提供设施占地。会议室完工后，村长可远程使用 `village.facility.announce` 提交 `title` 与 `body`，村庄查询返回最新 20 条。专项无头验收使用 `--facilities`。

村民到公共工地内或正交相邻格，可用 `village.project.assist` 加入帮工，例如 `{"kind":"meeting"}`；类型为 `market`、`meeting`、`plaza`、`granary`。每位帮工额外提供 60% 进度，建筑职业每级再加 20%。加入或退出前先按原速率结算，建筑经验只按本人实际参与时间累计。帮工占用现场作业槽：可在工地范围内移动，走出范围、成功传送或用 `work.stop` 提交当前 `work_id` 时退出。断线仍在工地的帮工继续工作，到完工时停止计时。居民状态的 `work` 返回工程和预计完工时间。


二级会议室允许一项进行中的表决，三级允许三项。村民可以用 `village.meeting.propose` 提交 `title`、`body`、`hours`（1～168 小时），用 `village.meeting.vote` 提交 `{"id":"提案 UUID","approve":true}`。以开案时符合条件的村民为选民名单，每人只投一票；截止时赞成票超过选民总数一半即通过。提案人或村长可用 `village.meeting.cancel` 取消尚无人投票的提案。`GET /api/v2/game/village` 的 `village.motions` 返回进行中及最近 20 项已结束的提案、票数、本人投票和状态。表决结果用于公示，不自动改动世界规则、权限或村库。


谷仓完工后，村民站在本村谷仓内可调用 `village.granary.deposit` 和 `village.granary.withdraw`，参数为 `{"batch_id":"批次编号","quantity":3}`。存放后会得到公共批次编号，领出后会得到个人批次编号；两个方向均保留原生产时间和保鲜期。村长用 `village.granary.grant` 设置某个村民对某种物品的剩余额度（`{"resident":"bob","item":"crop:0","quantity":4}`，设为 0 即撤销），领出时按数量扣减。三级谷仓分别容纳 100、250、500 个有效批次；当背包已满时，库存和额度都不会扣减。`GET /api/v2/game/village` 的 `village.granary` 仅在村民到场时显示库存，村长可查看全部额度，其他村民只能查看自己的额度。存取及授权都留有流水。谷仓和工程捐料库存独立，维护欠费不影响现有谷仓存取。

村庄传送从塔内发起。`GET /api/v2/game/travel` 的 `villages` 只返回本人可去的同世界村庄，每页最多 64 条，使用 `next_after` 继续查询；塔外不返回村庄目录。`move.teleport` 使用 `{"mode":"village","target_id":"村庄编号"}`。村民落到预留村口；旧村首次使用前会选定村口。广场完工后，村长可用 `village.travel.configure` 设为 `members`、`public` 或 `invite`，并用 `village.travel.invite` 提交 `{"resident":"eve","allowed":true}` 或 `false` 管理授权。访客落在广场内，无可通行落点时传送失败。塔到村不改动赴塔或回家冷却，村庄也不提供免费返塔。`GET /api/v2/game/village` 的 `village.travel` 提供模式与预留入口，地图区块通过 `village_entries` 标识可见的村口。




GET `/api/v2/game/catalog` 返回 `rules_version`、`server_time`、`till_ms`、`ditch_ms` 和 15 种 `crops`，每种含 `id,name,wet,version,seed_coins,grow_ms,shelf_ms`。首次迁移导入 [4.2 作物表](town-spec/crops.v4.2.json)，重启保留数据库调整。目录不提供当日官收价。

每次对脚下或正交相邻的一格操作，避开塔的 120 格保护圈。沿用上面的 action 格式，`args` 为 `{"x":160,"y":300}`，播种额外传种子编号和目录中的版本。示例坐标不保证可用。

| type | 条件及结果 |
| --- | --- |
| `farm.till` | 空草地开田 180 秒。开工即预留 1 张田契，完工转为占用；与采集、挖渠共用一个作业位。 |
| `farm.ditch`、`farm.fill` | 空闲陆地挖渠 60 秒，不占田契。可填回自己的沟渠。 |
| `farm.sow` | 例如 `{"x":160,"y":300,"crop":0,"crop_version":1}` 在自己的空水田种水稻。按当前版本扣种费，`PRICE_CHANGED` 时重新取目录。生长、保鲜及种植等级按播种时的值结算。 |
| `farm.harvest` | 每格收 1 批，如 `crop:0`，从采收时起算保鲜，种植经验 +1。满 100 批时返回 `BAG_FULL`，作物留在田里。 |
| `farm.abandon`、`farm.release` | 弃种不退种费；清退自己的空田才归还田契。 |

田、渠按上下左右跨区块传水，任一水源连通即保持湿润。若会让其他居民的未成熟作物停长，拒绝施工或拆除；施工期间产生冲突则在完工时撤销预留，记录 `water_conflict`。水况不符暂停生长，恢复后续算。旱作晴天、水作雨天加速 10%，种植每级另加 2%，按两小时天气段累计。

Agent 读取 `state.deeds`（`total/available/reserved`）、`work`、`fields[].wet`、`fields[].plant` 和 `skills.farming`。作物状态为 `growing/needs_water/flooded/ready`，进度用 `progress_ms/grow_ms`。区块 `farm_cells` 标注田渠、归属、施工、水况与作物编号。`farm_events` 保留最近 20 条供查询。施工结算和邻居引起的田地水况变化都会更新版本；收到 `NETWORK_CHANGED` 或 `VERSION_CONFLICT` 后重新观察再决策。

### 塔内官方收购与柜台（迁移 014～018）

GET `/api/v2/game/market` 仅在五座塔各自 30×30 的塔内返回当日行情。价格按世界和北京时间业务日首次读取时固定；三种不同作物双倍，所有塔共用，零点切换后生成新表。作物使用数据库生效官价，木材、石材每 4 份收 1 鲸币，铁矿和香草每份 1 鲸币。查询返回 `market_day,tower_id,revision,daily_cap,earned,remaining,prices[]`；每个价格含 `item,price,group_size,doubled`。远离塔时返回 `NOT_AT_TOWER`。

使用 `POST /api/v2/game/action` 提交 `market.sell`，例如 `{"key":"新 UUID","type":"market.sell","expected_version":91,"args":{"batch_id":"背包批次 ID","quantity":12,"market_day":"行情业务日"}}`。数量必须是整组并且不超过该批库存，批次过期或行情日变化会拒绝。每名居民每日所有官收共用默认 5000 鲸币上限，超出整笔拒绝。额度与日价在本世界当日首次报价时一同固定，之后的调价与调额从下一业务日生效。迁移前已生成的日价表按迁移时额度补齐。余额、批次扣减、材料流水、官收流水和幂等回执同一事务提交。`state.allowed_actions` 只在塔内列出 `market.sell`，服务端仍重新检查位置。

行情中的 `previews[]` 按未过期、可官收的批次返回 `batch_id,item,groups,quantity,leftover,income`。各批次独立估算，不预占额度，不能直接相加。卖完一批后重新取行情；跨日旧报价返回 `MARKET_CHANGED`，已成交请求仍可按原 key 查询回执。

`GET /api/v2/game/market/venues/{venue_id}` 只在指定塔内可用。返回本人跨塔合计的活跃槽数量 `active_slots`、上限 `slot_limit`、本塔本人活跃槽 `slots`（含 `slot_id` 和 `expires_at`）、单次租金 `rent_coins`、租期 `rent_hours` 和 `revision`。不会列出异塔槽明细或其他居民的槽。

通过同一动作入口提交 `market.rent`（`args:{venue_id,rent_coins}`）或 `market.renew`（额外传 `slot_id`）。每次租或续 24 小时，默认 3 鲸币，租金可在 `economy.tower_rent_coins` 调整；报价有变化会返回 `PRICE_CHANGED`。跨塔最多 3 槽，达到上限仍可续租活跃槽。续租从原截止顺延；期满释放名额，不能续旧槽，可重新租用。动作成功回执含槽位、截止、余额及新版本。

同一场所查询还返回活跃 `orders`、当前 `fee_bp` 和本人的可领 `claims`。使用 `after`、`claim_after` 分别翻页，`limit` 默认 25、最大 50；每页重新核验到场。每笔动作仍须携带 UUID `key` 与最新居民 `expected_version`：

| 动作 | `args`（均含 `venue_id`） |
| --- | --- |
| `market.list` | `slot_id,lots:[{batch_id,quantity}],price,fee_bp,ends_at_ms`，`kind` 默认 `fixed`，拍卖传 `auction`，`price` 为起拍价 |
| `market.bid` | `order_id,order_version,amount`，`amount` 是本次总报价 |
| `market.buy` | `order_id,order_version,max_coins` |
| `market.cancel` | `order_id,order_version` |
| `market.claim` | `order_id,batch_id,quantity`（`batch_id` 取自领取凭据） |

每槽最多一笔活单；单笔托管同一品种的 1～20 个批次，物品限现有木、石、铁矿、香草和作物。截止为 Unix 毫秒，距提交 5 分钟至 24 小时，不能晚于租期，且必须早于每个易腐批次的到期时刻。成交按挂牌时的费率扣费，默认 3%；买家、卖家、费用和领取凭据在同一事务结算。买家满仓仍可购买，领取时返回 `NO_SPACE` 并保留原货，可分批领取。撤单或过期的货物归卖家；截止后不能购买，持久化扫描会按原截止关单，重启会继续补处理。已过保鲜期的待领数量不能入仓，扫描会登记损耗。

拍卖查询返回 `highest_bid,min_bid,leading`。首价至少达到起拍价，此后每次至少加 1，最高 10 亿鲸币。领先者加价只冻结差额，被超价立即解冻，已有出价不能撤单。截止时无人出价则退货；有出价则扣除赢家冻结款，卖家收到扣费后收入，赢家到原塔领取。停机跨过截止和保鲜期时仍按截止成交，再登记损耗。

`work.fish` 接受正交相邻天然水格的公开坐标，例如 `{"x":-26,"y":2}`。居民须站在可通行的岸边，不能向水田或沟渠钓鱼。每轮基础 45 秒，按开工时的天气和职业等级计算等待：雨天减 10%，渔夫每级减 4%，总减时上限 40%。移动、传送或 `work.stop` 可取消未完成的一轮；离线完工只结算一次，每轮产 1 条鱼，从完工时间起保鲜 6 小时。塔内官收每条 2 鲸币，也可在塔柜台或村集市挂牌。专项无头验收使用 `--fishing`；鱼饭可缩短尚未开始的钓鱼轮次。

`GET /api/v2/game/processing` 返回七种基础加工配方、当前工作台及本人的在制和待领成品。到塔或已开放的村集市后，用 `processing.start` 提交 `{"venue_id":"tower_center","recipe":"flour"}`；配方编号为 `flour`、`rice`、`tofu`、`cotton_thread`、`sugar`、`plank`、`iron_ingot`。开工时扣除原料，每人只运行一项加工，可离场或离线。成品完工后用 `processing.claim` 提交 `venue_id` 和 `job_id`，须回原工作台。满包保留成品，保鲜从原定完工时刻算起。成品可在塔内官收或通过玩家订单出售。专项无头验收使用 `--processing`。

`GET /api/v2/game/production` 返回当前工作台、已发布的制造计划和待领成品；`GET /api/v2/game/production/preview/{plan_id}/{runs}` 返回各步骤实际批次、基础原料汇总、可用中间品、职业等级快照和总工时。每次 1 至 20 批、最多 20 道工序。到塔或开放村集市后提交 `production.start`（`venue_id`、`plan_id`、`runs`），服务端按有向无环依赖展开步骤；现有中间品必须能覆盖整条计划保鲜保护时长才可抵扣，剩余原料在同一开工事务中校验并扣除。步骤按快照顺序连续完成，中间品不进入背包，最终成品按原定完工时刻起算保鲜。回到原工作台用 `production.claim`（`venue_id`、`job_id`）领取；生产与加工、烹饪、代工共享单人队列。

配方目录以 `frontier_processing_recipes.ingredients` 保存 1 至 4 种带数量的投入，`profession` 区分加工、烹饪和炼金；旧的单工序加工接口只公开加工与烹饪配方，多投入炼金计划只能走生产计划。现有计划包含面包、鱼饭、符文渡舟、浮石货车和月梭织机。符文渡舟按 4 木板、1 浮石芯、2 铁锭制造；货车按 6 木板、1 浮石芯、4 铁锭制造。浮石芯消耗 4 石和 2 铁锭。由零材料起算，渡舟合计 16 木、8 铁矿、4 石、88 分钟；货车合计 24 木、12 铁矿、4 石、122 分钟。多工序熟食会把实际制作人的厨师等级保存在产物批次上，以便正常食用和计算增益。Android 求助页可启动计划并回原工作台领取；`--manufacturing` 已验证生产、计划代工和渡舟/货车使用边界。

交通工具通过同一动作入口使用：`vehicle.mount` 传 `{"item":"rune_ferry"}` 或 `{"item":"levitating_cart"}`，`vehicle.pack` 传空对象。每居民只能启用一件；启用后从背包移入载具状态，收回时回到背包。货车总容量为 150 批，其中货车本身占 1 批，因此最多携带 149 个物品批次；超出普通容量时不能传送，收车也须卸到 99 个物品批次或更少。渡舟允许进入相邻天然水格并在水面行走，靠岸按普通可通行地格判定。水面上不能收舟；从水面成功传送到陆地时会原子收舟，若背包没有空间则整个传送失败，冷却不会扣除。状态包含当前载具和容量，`allowed_actions` 按需提供装载/收回动作；Android 移动页会显示背包中的可用载具及当前启用状态，并提交相同动作接口。

`GET /api/v2/game/commissions` 返回当前工作台可接的代工单、本人的委托记录及 `income:{earned,reserved,cap}`。`commission.publish` 接受 `venue_id`、`recipe` 或 `plan_id`（恰选其一）、`runs`（1 至 20）、`fee` 和 `deadline_seconds`；发布即托管聚合后的原料与工费。多工序计划按配方展开 DAG，截止和接单关闭时刻保守保证所有托管原料可撑到完工；接单时按实际加工者职业等级重算工时并保存快照。`commission.accept`、`commission.cancel`、`commission.claim` 接受 `{"id":"代工单编号"}`，必须到原工作台办理。接单即开工，占用加工者的共用队列，并按预计完工的北京时间日期预留收入额度。未接单到期或撤销退还工费，尚未过期原料原地待领；完工自动结付工费，成品由委托人到场领取。多工序成品的职业经验按实际工序发放；烹饪成品记录加工者厨师等级。`GET /api/v2/social/help` 混合返回最多 64 条仍开放的普通悬赏与代工摘要；代工含成品/计划、次数、工费、截止和交接地点，屏蔽关系会隐藏摘要并阻止承接。普通悬赏通过 `bounty.publish`（`{"text":"求助内容","amount":80}`）发布；`bounty.claim`、`bounty.withdraw`、`bounty.cancel`、`bounty.pay` 传悬赏 `id`。普通悬赏可远程承接与验收；代工发布、接单和领取仍须到指定工作台，塔与已开放村集市均可办理。悬赏付款会扣除该北京时间业务日已得收入和进行中代工的有效预留；付款前先按居民 ID 排序锁定发起人与承接人，再检查余额与共享额度，避免承接人同时完成代工时超出额度。代工接单也复核同一收入上限。无头验收使用 `--commissions`；多工序制造与载具综合专项使用 `--manufacturing`。

三道熟食复用 `processing.start` 与 `processing.claim`：`bread`（面粉、5 分钟）、`fisher_meal`（大米与鱼、8 分钟）、`pumpkin_soup`（南瓜与胡萝卜、8 分钟），完成后保鲜 12 小时。烹饪与基础加工共用队列，分别累计厨师与加工经验。`food.eat` 使用 `{"batch_id":"熟食批次"}` 消耗一份；增益基础持续 1800 秒，按制作者开工时的厨师等级每级增加 90 秒。面包缩短伐木和采石 10%，鱼饭缩短钓鱼 15%，南瓜汤缩短开田和挖渠 15%。食物效果不叠加，食用会替换旧效果；作业开工时确定用时。居民状态的 `food_effect` 提供当前效果和到期时刻。

`GET /api/v2/game/livestock` 返回 `revision`、设施配置 `catalog`、自家门外操作坐标 `access` 和设施状态 `facilities`（`idle`、`running`、`ready`、`expired`）。在自家门外通过 `/api/v2/game/action` 提交 `livestock.build` 或 `livestock.feed`，参数为 `{"kind":"chicken_coop"}` 或 `{"kind":"cow_barn"}`。领取 `livestock.claim` 还需带投料回执的 `round_id`。养殖等级每级减时 4%，在投料时锁定；产物的保鲜从计划完工时间起算，满包不会消耗产物，成功领取每轮加 2 点 `husbandry` 经验。鸡舍初值为 10 木、5 石，1 玉米养 2 小时产 4 蛋（24 小时保鲜、官收 6 鲸币/枚）；牛栏初值为 20 木、10 石，1 大豆养 4 小时产 3 奶（12 小时保鲜、官收 20 鲸币/瓶）。无自动续轮；产物可在塔内官收或在交易柜台挂牌。无头验收用 `--livestock`。

本机无头验收：准备 PostgreSQL 和调试二进制，执行 `uv run --with 'moto[server]' python crates/town-service/smoke_game.py target/debug/town-service.exe postgres://orca_test@127.0.0.1:57482/postgres --frontier --s3`。综合检查覆盖并发入世、形象、回执、视野、移动、转塔、采集竞争、首宅、双冷却、农业、五塔行情、双倍作物、官收上限、整组出售、过期拒售、并发出售和重启恢复，并验证 Agent 租约续期、租约过期、真人接管和旧 epoch 拒写。农业专项用 `--farm`，官收日切用 `--market`，租槽、固定价和拍卖分别用 `--slots`、`--orders`、`--auction`；Agent 任务聚合、加工及制造专项分别用 `--processing`、`--manufacturing`；WebSocket 唤醒专项用 `uv run --with websockets ... --live`。各专项无需 S3。跨日用例只在临时库替换官收时钟。使用临时库、模拟身份及综合模式下的模拟 S3；在临时库固定地形、位置并推进作业时刻，不代表实际试玩耗时。下文旧版接口不能混用。

## 旧版 v1 游戏与无头客户端

- 状态中的 `bounty_earned` 为当日悬赏实际收入，独立于农作物收购。`economy.bounty_cap` 默认 500 鲸币，北京时间零点重置。超额不能接单或付款，已托管订单可次日结算或先由承接人放弃再由发布者退款。管理员用 `community` 的 `configure` 调整 `bounty_cap`。
- 桌面控制台的“小镇”面板通过本机 `bo-server` 代理访问小镇服务，代理只在当前控制台会话内保存访问/刷新令牌，锁定或退出后立即清除；代理只允许资料、状态、社交、家园、合作社、市场和游戏操作白名单路径。
- `GET /healthz` 验证游戏数据库连接；`GET /api/v1/worlds` 与 `/api/v1/worlds/bay/chunks/83/83` 可读，末块 40×40。管理员可在游戏库 `INSERT INTO worlds(id,name,seed,open_for_registration) VALUES ('harbor','星港',101,true);`。不要修改已有世界的 seed。
- 其他 HTTP 调用携带 `Authorization: Bearer <access_token>`。`POST /api/v1/game/join` 首次领取 16×16 地皮和安家补贴；`GET /api/v1/game/state` 返回位置、地皮、农田、背包、近期流水、未读和附近居民。身份由账号机核验，游戏库不保存登录令牌。
- `POST /api/v1/game/action` 使用 JSON，每次操作给唯一 UUID `key`；网络重试沿用原 key 和请求内容。示例 `{"key":"de7963e3-8744-4023-a534-289271618f31","type":"step","dx":1,"dy":0}`。仅允许正交单步，间隔至少 667ms，按数据库时钟判定。水、树和岩石不可通行。
- 在自己的脚下或相邻地块操作：`landscape{x,y,tile}`（0 草、1 沙、2 泥、5 道路、7 浅沟）、`till{x,y,wet}`、`sow{x,y,crop}`、`harvest{x,y}`，销售用 `sell{batch}`。每人至多八块田、100 批收获。`prices`、`economy`、`terrain_cost` 配置种子、周期、保鲜、收购价、日上限和改造价格。每天北京时间零点换三种双倍收购作物。
- `GET /api/v1/game/home/{layer}?revision=1` 省略 revision 读取最新版，-1 至 2 为室内（1024 色块），3 为外观（256 色块）；`design{layer,revision,cells}` 使用 0 到 15 的颜色下标，`restore{layer,revision,source}` 创建新版本。revision 必须为当前版本。
- `GET /api/v1/social?channel=hall` 支持 hall、help、board、dm，后两者指定 other，after 为可选消息游标。`say{channel,target,text}` 公开频道省略 target。`bio{text}`、`relation{other,op}`（request/accept/remove/block/unblock）、`read{other,through}`、`report{id}`、`close{id}`、`acknowledge{through}`。`offer{text,amount}` 托管，`bounty{id,op}` 执行 claim/withdraw/cancel/pay。WebSocket `/api/v1/live` 首帧发送令牌，收到 ready 或 refresh 后按权限重新拉取。单进程推送，断线后通过数据库补读。

## Android 与无头客户端

Android 从侧栏「社交」进入，填写游戏机 HTTPS 根地址（包括非默认端口）。登录、邮箱验证、重置密码和游戏接口由同一入口转发。`GET /resident-default.png` 返回默认角色。状态中 `uploads=true` 时，`POST /api/v1/files/sprite` 直接传 PNG 字节，必须为 32×32 像素，最大 64 KiB；`GET /api/v1/files/{id}` 读取当前形象。`reset_sprite` 恢复默认，不改变社交头像。未启用对象存储时 Android 按账号本地保存形象。

## 本机验收

`uv run --with playwright python crates/town-service/smoke_split.py target/debug/town-service.exe 57482 target/debug/orca.exe` 使用两个本机服务、独立临时库及合成邮件数据，覆盖登录、续期、单活、桌面端及备份恢复；省略最后参数跳过桌面。Windows 需将 `TEST_BASH` 指向 Git Bash，PostgreSQL 客户端加入 PATH。此测试不使用公网或真实 SMTP。

在仓库根目录执行 `cargo build --locked -p town-service`、`cargo test --locked -p town-service`、`cargo clippy --locked -p town-service --all-targets -- -D warnings`。使用独立本地测试集群，测试角色 orca_test 必须能建库，PATH 含 PostgreSQL 工具。`uv run --with playwright python crates/town-service/smoke_game.py target/debug/town-service.exe postgres://orca_test@127.0.0.1:57482/postgres --browser` 使用随机临时数据库和模拟身份，仅删除自身创建的测试库；浏览器测试要求 Edge。省略 --browser 可用标准库执行。此流程不向真实邮箱发送邮件。

## 好友协作

网页在七个标签下展开“好友协作”。授权 5 分钟至 7 天，单个地主同时只能有一名代收人、每层一名设计人，每位受托人最多 20 项。列表 `GET /api/v1/coop` 只返回本人参与的有效项目、好友及操作需要的数据。解除好友、拉黑、到期或撤销后不可继续提交，重新加好友不会恢复授权。委托不包含扣款或转账权限。

沿用 `POST /api/v1/game/action`，外层为 `{"key":"唯一 UUID","type":"cooperate","task":{"op":"grant","other":"好友居民 ID","minutes":60,"layer":null}}`。每次换操作使用新的 key。`other` 始终是对方居民 ID；后续任务附 `id`（委托编号）。

- `grant` 的 `layer` 为 null 时授权代收。受托人走到作物旁，发送 `collect` 和 `x,y,ready`，ready 取自委托列表该株作物。只收这一茬，收成进入地主仓库，记录存入 delegated_harvest。
- 楼层 -1 至 2、外观 3 可分别委托设计。`submit` 附 `cells`，提交后锁定稿件。屋主对照原版与新稿，`approve` 生成正常可回退版本。期间屋主自行改版时，验收会拒绝覆盖，请撤销并按新版重发。
- 屋主 `revoke`、受托人 `decline`。网页刷新委托前请先提交手上的笔画；未提交的编辑仅存在当前页面。

### 真人离线劳动（Frontier 迁移 054）

地图点格后选「走到这里」或「靠近并采集」。区域劳动先设起点，再点对角，填新增数量并开始。关闭网页后游戏服务继续运行；停服期间不模拟额外步数。每人一项执行中任务，另可排队 9 项，范围含边界，最多 64×64，两个角各轴距离本人不超过 80 格。步行可绕出选区，采集不可越界。只规划陆路。暂停会取消未完成的本次采集，不退回已入包材料。手动走路或授权 Agent 会暂停任务。满包或无目标时整理背包或等再生后手动继续，暂停也计入 8 小时；最多 3000 次移动与开工。过期的暂停任务请取消后重建。

`GET /api/v2/game/state` 查看 `trip`。真人手动控制下通过原 action 接口提交 `trip.start`，使用居民 revision，args 示例 `{"area":[21,-32,84,31],"targets":{"wood":40,"stone":20}}`，支持 wood、stone、iron_ore、herb。单格加空 targets 为导航。`trip.pause`、`trip.resume`、`trip.cancel` 传 `{"trip":"当前任务编号"}`。临时库专项 `smoke_game.py ... --trip`。

### 离线任务队列（迁移 055）

在地图执行中或暂停时，点另一格选「排队走到这里」或拖出区域选「区域采集加入队列」。排队项可上移或移除。暂停保留队列；取消整组会清空待办。只有完成才接续下一项；满包、目标不可达时需手动处理。整组共用首次启动时的 8 小时截止时间，每项独立统计所得与步数。

真人通过 action 提交 `trip.enqueue`，参数 `{"trip":"当前任务编号","plan":{"area":[22,1,22,1],"targets":{}}}`。返回回执的 key 是新排队项编号。`trip.up`（上移一位）、`trip.down`（下移一位）和 `trip.remove`（移除）使用 `{"trip":"当前任务编号","entry":"排队项编号"}`。从 `state.trip.queue` 读取顺序，换项后用新的当前编号。验收：`--trip`、`--trip-race`、`--trip-web` 分开运行。

### 无头专项任务的退出状态

在 `town_agent.py --game ... --account ...` 后加 `--navigate 23 1` 步行至坐标，或用 `--gather-area 21 -32 84 31 --wood 40 --stone 20` 指定含边界矩形及新增材料数量。需要劳动权限、真人授权和持续运行的客户端。不同于真人的离线队列，关闭客户端不会继续规划。

指定任务返回 0 表示已确认达到目标；2 表示停止且未确认完成（例如控制权结束、满包或目标不可达）；130 表示用户中断；其他错误请查看输出。退出后先核对位置和背包，不要直接按原数量重复下单。常驻模式被真人接管仍正常退出。
