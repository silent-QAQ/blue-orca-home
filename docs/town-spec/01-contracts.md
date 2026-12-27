# A · 固定模块与服务契约（4.2）

[返回开发计划](../town-agent-development-plan.md) · [世界](02-world.md) · [经济](03-economy.md) · [运行与迁移](04-delivery.md) · [验收](05-acceptance.md)

这份规格同时记录目标行为和实现边界。现行 `/api/v2` 路由与事务入口见 [game.rs](../../crates/town-service/src/game.rs)，实际可用接口以[服务说明](../town-service.md)为准；本文件没有明确标成“已实现”的目标仍未验收。游戏仍为一个 Rust 服务、一个权威游戏库；模块是代码边界，不要求拆进程。账号服务与账号库独立。

## A1. 谁能改哪份数据

每行只允许该模块写对应业务记录。跨模块调用传同一个数据库事务；禁止先扣钱再发异步消息尝试发货。表名为逻辑名，允许复用现有表。所有游戏实体带世界归属或经不可变外键唯一确定世界。

| 编号 / 阶段 | 固定业务模块 | 独占写入与关键约束 | 其他模块调用它做什么 |
| --- | --- | --- | --- |
| M01 / F01、F08 | 居民与控制 | 居民、入世回执、控制租约、授权与预算；每账号默认一居民，每居民一控制版本 | 核验邮箱已验证、操作者、权限与支出 |
| M02 / F01、F09 | 角色形象 | 资源清单、状态图、发布版本；每居民仅一生效版本 | 发布前验证，读取当前外观或回退图 |
| M03 / F02 | 世界与移动 | 坐标、朝向、场景、塔、天气时段、移动时刻、传送冷却、地形覆盖与占地索引 | 判断可见、可达、场所和预留地格；唯一能移动居民的模块 |
| M04 / F03 | 资源与田地 | 采集点、再生代次、田契占用、农田、沟渠、水况、生长进度 | 申请现场作业、重算灌溉；向 M05 请求收支 |
| M05 / F01、F04 | 资产与账本 | 钱包、冻结、流水、批次、容器、唯一设备归属、每日额度；余额与数量非负 | 发放、消费、托管、转移、解冻；村库与私人钱包分账户 |
| M06 / F04、F06 | 场所交易 | 市场、槽租约、挂单、拍卖、代工单、领取凭据；同槽最多一张活单 | 重新检查到场，驱动 M05 转移、M08 开工 |
| M07 / F03、F05 | 家园与施工 | 宅地、楼层、静态像素画布、蓝图、编辑权限、租约、主住所、工程及帮工分段 | 向 M03 申请用地；向 M09 查许可；提供合法入口、入住与工时；画布不提供行走、家具或室内交互 |
| M08 / F06、F06a | 职业与制造 | 配方版本、生产队列、经验、食物效果、养殖、载具使用状态 | 计算工期、产出和移动能力；不得直接修改背包或坐标 |
| M09 / F07 | 村庄 | 提案、同意、成员、辖区、审批、设施、账期；一居民至多一村 | 以 M07 实际主住所算入住，以 M05 结村账，向 M03 登记边界 |
| M10 / F08、F09 | 社交与自主决策 | 沿用聊天、好友、论坛等；另存个人目标、计划、建议、唤醒点 | 只能发与真人同权限的命令；消息、声誉和模型输出不能直接发资产 |

以下三项为 **[新增·实现模块]**，合入对应里程碑，复用已有回执、任务和事件表，均不新增游戏玩法：

| 编号与标记 | 责任和接口 | 禁止承担的责任 |
| --- | --- | --- |
| T01 [新增·实现模块] 命令入口，F01 | `execute(context,command)` 统一身份、幂等、锁、事务、错误和回执 | 不信任客户端提交的身份、时间、奖励、可见范围或报价 |
| T02 [新增·实现模块] 时间推进，F02 起 | `advance(entity,until)` 与到期队列共用结算函数，业务模块决定结果 | 不按在线心跳累计进度，不另写第二套结算规则 |
| T03 [新增·实现模块] 观察与事件，F02 起 | `observe(viewer)`、`changes(cursor)` 统一裁剪快照、地图、离线通知和订阅 | 不向 Agent 提供全图、其他居民计划或越权数据 |

## A2. 身份、控制与读写范围

账号机核验邮箱、登录、找回、刷新和 Agent 密钥。当前 `/api/v1/me` 返回 `account_id / resident_id / actor_kind / client_id / expires_at / server_time`；`actor_kind` 是该会话的 `human` 或 `agent` 客户端类型，撤销和过期由账号机在每次核验时拒绝。游戏机要求这些会话字段有效，并以 resident_id 执行业务权限校验。当前没有细粒度 `scopes`，Agent 会话与真人会话拥有相同的居民动作权限；控制租约、预算与分级 scope 仍属目标设计，不能视作已实现。认证不可用时拒绝无法核验的交互；既有拍卖、作物等照常推进。邮件、口令、密钥与令牌不进游戏回执、日志和聊天。

| 身份 | 能读 | 能写 | 明确禁止 |
| --- | --- | --- | --- |
| 已验证、未入世 | 开放世界、出生塔摘要、自己的形象草稿 | 选择形象、入世 | 查区块、领两份初始资产 |
| 本人旁观 | 自己的状态、跟随视野、计划与账本 | 建议、授权、暂停、接管、撤销、个人账号设置 | 与 Agent 同时操作角色、替另一个居民签字 |
| 本人接管 | 同上 | 依场所和产权执行游戏动作、交还 | 改时钟、绕开额度或冷却 |
| 常驻或外接 Agent | 授权范围内的本人游戏观察 | 当前租约及预算允许的动作 | 刷新用户密码、自己扩权、读取他人私聊、分身操作 |
| 村管理者、屋主、房客、受托者 | 本角色允许的提案、设施、租约或指定画布 | 仅相关资源的批准、编辑或领用 | 从组织身份推导出他人钱包、仓库或控制权 |
| 运维管理员 | 独立管理接口内授权的世界状态、举报与审计 | 建世界、开放注册、配置、处理举报、暂停违规账号 | 通过玩家入口代签或静默改余额；纠错必须有原因和补偿流水 |

## A3. 接口与数据格式

游戏已实现的语义统一在 `/api/v2` 下，以下路径省略该前缀。账号接口沿用 v1。接口实现状态、参数和错误以[服务说明](../town-service.md)为准；此表是契约目标，不意味着表中每条路径均已实现。UTF-8 JSON，标识符视为不透明字符串，世界格为带符号整数；区块号非负；金额、数量为整数，禁止 NaN、小数、负价和溢出；绝对时间用 UTC RFC 3339 毫秒格式，时长用 `_ms`，响应均带 `server_time`。示例仅列相关字段。业务日显示按北京时间，不从设备时区推算。

| 方法与路径 | 参数与结果 | 访问边界 |
| --- | --- | --- |
| `GET /worlds` | 开放世界、可选塔 ID、名称、坐标、资源类型摘要 | 不下发世界种子或资源坐标列表 |
| `POST /game/appearance/images` | 单帧 PNG；返回临时 `asset_id`、摘要和尺寸 | 已验证本人或被授权的 Agent；只暂存，整套发布后才生效 |
| `POST /game/join` | `key,world_id,tower_id,appearance_version`；返回居民和开局回执 | 默认形象用 `default`；已入世返回现有归属，不重新选出生点 |
| `GET /game/state` | `revision,control,location,window,weather,cooldowns,wallet,inventory,activities,home,village,allowed_actions,cursor` | 无房 `home:null`；余额区分可用、冻结；动作提示不授予权限 |
| `GET /worlds/{world}/chunks/{cx}/{cy}` | `view_epoch`；有效矩形、可见格与覆盖版本 | 先验当前窗口再查缓存；室内不读室外块 |
| `GET /game/catalog` | `rules_version`、作物与图纸、各级费用、经验门槛 | 静态规则；无远处当日价格、订单或库存 |
| `GET /game/market` | `market_day,tower_id,revision,daily_cap,earned,remaining,prices[]` | 仅塔内；五塔共享世界与北京时间日价 |
| `GET /game/travel` | 已知塔与可去村庄、准入、冷却、主住所可用状态 | 坐标是地标，不附远处地图或交易状态 |
| `GET /game/tasks` | 本人现场作业、工程、生产、委托、到期与待领，按类型分页 | 只看本人的进度与交接地点，不能代替场所查询 |
| `GET /game/control` | 当前操作者类型、授权、本人目标、待处理建议、预算余量 | 本人可见全项，Agent 只见自身授权，其他人不可见 |
| `GET /game/market/venues/{venue_id}` | `after,limit`；本场所订单、租期与订单版本 | 到场；翻页重新验证；本人异地只看状态通知 |
| `GET /game/home/{id}/{layer}` | 当前尺寸、画布版本和该层像素作品 | 屋主及其 Agent 可读写已解锁画布；读取和保存不改变世界位置，也不授权家具、设备或室内交互 |
| `GET /game/villages/{id}` | 名录摘要；成员按权限附审批、项目和村账 | 非成员不能借此读境内地图或成员位置 |
| `POST /game/preview` | `type,args`；返回成本、时间、缺料、可见冲突、规则版本 | 与执行共用校验；不扣费、不占位、不保证成交 |
| `POST /game/action` | 下表命令；返回回执、变化摘要或结构化错误 | 每次只提交一个业务意图；一笔交易可含多个账本分录 |
| `GET /game/receipts/{key}` | 本人指定请求是否已提交、业务结果编号 | 超时后先查；不重放旧地图片段或已撤销的隐私内容 |
| `GET /game/events`、`WS /live` | `after,limit`；返回可见事件和下一游标；WS 提醒有变化 | 离线补拉以持久化记录为准，见 D3 |

建议命令词典：同类动词用 `域.动作`，下表逗号后的动作沿用同一前缀。字段仅列业务主键与关键参数；目标实体有版本时写入必须带 `expected_version`，不存在的对象用唯一约束防并发。所有场所参数均由服务端与真实位置比对。

| 命令组 | `args` 最少内容或约束 |
| --- | --- |
| `appearance.publish`、`control.pause,take,release,grant,revoke,suggest` | 资源清单与状态图，或控制目标、授权范围、建议和预算；控制命令仅本人 |
| `control.renew` | 仅当前外接 Agent 持有者，校验有效租约与版本，不可自行恢复已过期租约 |
| `move.step,teleport,enter,exit,floor` | `dx,dy` 或 `mode,target_id` 或 `home_id,layer,entry_id`；不接受任意落点 |
| `terrain.change,restore`、`work.gather,fish,stop`、`farm.till,ditch,fill,sow,harvest,abandon,release` | 节点 ID 与代次、目标格与地形类型、种子 ID 或现场任务 ID；弃种与清退分开 |
| `home.build,expand,relocate,assist,leave,save,restore,permit` | 锚点、许可、工程、图层及版本或受托范围；建筑用料由服务器算。家园画布没有家具、行走或室内交互命令 |
| `rent.offer,sign,renew,end,bind,unbind,claim` | 房屋、日租、天数、报价版本、租约、主住所 ID 或门外退物凭据 |
| `market.sell,rent,renew,list,buy,bid,cancel,claim` | 场所、批次及数量、槽位、售价或竞价、截止时间、订单或领取凭据 |
| `market.sell`（开荒首期） | `batch_id,quantity,market_day`；仅塔内整组出售，回执绑定价格日 |
| `market.rent,renew`（开荒首期） | `venue_id,rent_coins`；续租另传 `slot_id`。报价和居民版本从本塔 `GET /game/market/venues/{venue_id}` 取得 |
| `market.list,buy,cancel,claim`（固定价） | 除 `venue_id` 外，挂牌传 `slot_id,lots,price,fee_bp,ends_at_ms`；购买传 `order_id,order_version,max_coins`；撤单传 `order_id,order_version`；领取传 `order_id,batch_id,quantity`。详见 [服务接口](../town-service.md) |
| `craft.start,claim`、`commission.post,accept,cancel,claim` | 工作台、配方与次数、材料清单，或场所、委托、工费和期限 |
| `production.start,claim`（开荒首批） | `production.start` 传 `venue_id,plan_id,runs`，批次 `1..20`；`production.claim` 传原 `venue_id,job_id`。计划预览使用 `GET /api/v2/game/production/preview/{plan_id}/{runs}`，提供面包、鱼饭、符文渡舟、浮石货车和月梭织机计划；熟食保存厨师等级。载具操作为 `vehicle.mount,pack`；`--manufacturing` 已通过临时 PostgreSQL 专项。详见 [服务接口](../town-service.md) |
| `food.eat`、`husbandry.build,feed,collect`、`device.place,pack,use,land` | 批次、设施、设备实例、授权位置或邻接岸格 |
| `vehicle.mount,pack`（开荒首期） | `vehicle.mount` 传 `item`（`rune_ferry` 或 `levitating_cart`）；`vehicle.pack` 传空对象。渡舟水面行走由 `move.step` 完成；水面传送自动收回，背包满时整笔失败。货车 150 批容量含载具本身，载货上限 149 批 |
| `commission.publish`（计划代工） | `venue_id` 加 `plan_id` 或 `recipe` 其一，另传 `runs,fee,deadline_seconds`；计划原料托管、按实际承接者快照各职业工时，成品与加工经验归属按合同结算 |
| `village.propose,consent,commit,cancel,apply,approve,leave,transfer,role,permit,expand,build,donate,withdraw,access,notice,vote` | 版本化提案、成员、出资份额、地块、角色、设施或物资；同意与拒绝都是明确决定 |

例：已在东南塔、持有控制版本 8，购买一个 100 鲸币的整单。价格必须与挂单版本相符；预期价仅作防误买上限。

```json
{"key":"c5d76628-118c-421c-81ef-c013182227ff","type":"market.buy","expected_version":4,"args":{"venue_id":"tower_se","order_id":"cf8bfb43-2a4a-4b30-a938-cd8999279c35","order_version":1,"max_coins":100}}
```

```json
{"ok":true,"key":"c5d76628-118c-421c-81ef-c013182227ff","server_time":"2026-12-24T02:00:00.000Z","revision":91,"result":{"order_id":"o17","status":"sold","paid_coins":100,"claim_id":"q18","venue_id":"tower_se"}}
```

```json
{"ok":false,"server_time":"2026-12-24T02:00:00.000Z","error":{"code":"NOT_AT_VENUE","retry":"after_move","details":{"required_venue_id":"tower_se"}}}
```

失败例仅回显请求中已知的场所，不泄露订单是否存在。客户端按 `code` 分支，不解析中文提示。

## A4. 一次命令怎样提交

1. 验证身份、限流、解析类型与字段。缺字段、未知操作、越界数值直接拒绝。`key` 为每个业务意图独立生成的 UUID。对规范化后的版本、命令类型、控制版本、目标版本和参数做摘要；网络重发不得换 key。
2. 以 `(resident_id,key)` 排他认领回执。相同摘要且已成功只返回允许查看的原结果；不同摘要返回 `KEY_REUSED`。并发相同请求等首笔结果，不同时执行。回执保留业务引用，即使归档也不能让旧 key 再生效。无副作用的失败不消耗 key；改参数或版本用新 key。
3. 先推导涉及对象，再按固定顺序锁定：世界的空间索引分区 → 居民及控制权 → 提案、工程、槽位、订单等业务行 → 钱包与额度 → 容器、批次及设备。每类按稳定主键升序；新发现更早的锁需回滚重取。空间写锁含预留地与征询圈相交的分区，防止查询后插入。只锁相关行，不锁整个世界。
4. 获锁后以数据库当前时刻为判定点，先推进相关到期状态，再重验版本、地点、控制、额度、材料、产能与产权。若到期使本次请求失效，允许独立提交已到期的系统结算，不能提交被拒命令的任何扣款。事务重试重新取时并校验。
5. 一次提交状态、资产分录、事件和回执，提交后才唤醒订阅者。外部通知失败只重投事件。多方交易用同一 `operation_id`，每条旧账本 `key` 派生不同的分录序号。正常消费无负余额，退款退回原出资账户。管理员纠错只追加反向分录。

### 错误与恢复

| HTTP / 示例 `code` | 处理 | 不能做的事 |
| --- | --- | --- |
| 400 `INVALID_ARGUMENT`、`BAD_APPEARANCE` | 修正参数，保留上一版形象 | 原样循环发送 |
| 401 `AUTH_REQUIRED` | 刷新一次，失败进入等待授权 | 用其他居民身份重试 |
| 403 `NO_PERMISSION`、`NOT_AT_VENUE`、`OUT_OF_VIEW` | 请求授权、实际到场或换窗 | 用 ID 枚举远处对象 |
| 409 `CONTROL_LOST`、`VERSION_CONFLICT`、`KEY_REUSED`、`TARGET_BUSY` | 停止旧控制，或重读后重新决策 | 自动接受涨价、接管或更改签字内容 |
| 409 `NO_SPACE`、`INSUFFICIENT_FUNDS`、`CAP_REACHED`、`EXPIRED`、`BLOCKED` | 返回本人可见的缺口、余量或下一可用时刻 | 部分扣费后报整单失败 |
| 429 `COOLDOWN`、`RATE_LIMITED` | 遵守 `retry_at`，移动与传送分别计时 | 并发补发积攒步数 |
| 503 `TEMPORARY` 或网络中断 | 先查原回执；未知则原 key 退避重试，建议 1、2、4、8、30 秒封顶 | 以超时推断交易失败、换 key 重买 |

## A5. 时间、任务与配置

- 所有资格窗口采用 `[start,end)`。`now=end` 已不能出价、续旧租、消耗过期物；冷却和到期任务在 `now>=due_at` 可执行。独立时钟不因日切、换世界入口或客户端时区改变。进度用整数毫秒乘基点或等价精确数保存，中途不取整，最终完成时刻向上取整到毫秒。
- 任务至少持久化 `kind,entity_id,generation,due_at,status,lease_until,attempts`；唯一键为前三项，分期任务另加账期。进程只短暂认领，到期未提交可重领；事务内检查实体状态与代次，旧定时器无副作用。服务启动扫到期项，再处理未来项。现场作业不是通过模型定时轮询。
- 按**应发生时间**而非扫描时间补算。先结算到边界前的有效劳动，再按同刻顺序处理：在制完成与拍卖关单 → 有效期、租期、权限和槽位到期 → 新天气、账期与新条件启用 → 玩家请求。对同一实体保持因果顺序。拍卖必须早于物品到期，不能用处理次序挽救非法挂单。生产完成与租约同刻，产物仍归原权利人。
- 配置以 PostgreSQL 生效版本为运行时唯一依据。变更带 `version,effective_at,operator,reason,before,after`，预览与提交不一致则重新报价。种价、工期、产出、手续费、租金锁在相应业务建立时；天气和水况按实际时间段算；日额度、双倍价下一业务日切换。旧合同不追溯改价。硬约束如世界尺寸、编号和层映射只能走迁移。
- 建议限流按账号、居民及登录来源分别计数；游戏读每秒 20 次、写每秒 5 次、订阅每居民最多 3 条为联调初值。移动仍受 667 毫秒限制。控制权撤销有独立通道，避免 Agent 用尽普通写额度令本人无法接管。
