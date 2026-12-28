# 旧小镇离线切换（game_010 → game_053）

`tools/legacy_cutover.py` 只用 Python 3.10+ 标准库读写文件，不连接数据库。它生成**供审核的隔离库 SQL**，不执行 SQL、不改旧库、不切流。严禁绕过 `game_011` 的非空检查。下列命令是运维演练步骤，不表示已经演练或上线。

## 1. 截止与清点

先停新增挂单，在旧业务内结清订单、原路释放冻结、处理过期物品与授权。当天有旧官方收购收入时，跨上海业务日再切，以免额度重置。停所有写入、任务与对象清理，记录准确 UTC 秒、WAL 游标和服务版本，保留独立可恢复数据库备份、配置、对象版本清单及镜像。账号库不参与。全程用受限目录，导出的 JSON 和 SQL 含私聊和回执，不能提交仓库。仅适合能放入内存的数据库副本。

```text
python tools/legacy_cutover.py export export.sql
psql -XqAt -v ON_ERROR_STOP=1 -d old_readonly_copy -f export.sql -o staging/source.json
python tools/legacy_cutover.py plan staging --out preview.json
```

`psql` 须使用 UTF-8，导出只读停写副本。将完整对象备份按 `town_files.id` 原样放入 `staging/objects/`，即使无对象也创建空目录。核对 `public` 表清单与工具 `LEGACY` 一致；有自定义表或触发器时停止，另行评审。`staging/decisions.json` 初始仅填 `{"cutoff":实际截止时间的Unix整数秒}`。生成的 `preview.json` 中 `issues` 非空时返回码 2；缺图、损坏数据等直接拒绝。每次重算使用新输出路径。

## 2. 迁址和去向

下面仅展示结构，示例值不能作为授权。坐标均为**减 5000 后**的世界格；只有 `fields` 的键使用原始绝对坐标。数据库内仍是绝对格。住宅中心默认原左上加 8，原室内访客落到被访住宅门口。旧田在旧宅内，逐格选新地，保留原湿度。旧宅为 6 级，原三楼无画也会有空白版本。未成熟作物以距离原成熟时间最后一毫秒的进度保存，原时间前不成熟；迁移前须确认新地水源符合原农田要求。

```json
{
  "cutoff": 1800000000,
  "plots": {
    "resident-id": {
      "center": [400, 800],
      "fields": {"5001,5002": [410, 800]},
      "consent": "屋主确认的地块 fingerprint",
      "site_checked": "地形审核通过的同一 fingerprint"
    }
  },
  "venues": {
    "delivery:42": {"tower": "tower_nw", "consent": "领取人确认的 fingerprint"},
    "stock:原批次UUID": {"tower": "tower_center", "consent": "合作社授权确认的 fingerprint"}
  }
}
```

先填坐标和塔，重算预览，再按 `plots`、`venues` 对应指纹取得书面确认。指纹仅绑定方案，**不代表签名或身份证明**。运维独立归档本人同意记录及地形审核材料。工具自动拒绝越界、塔保护圈、重叠及通道冲突；**不实现第二套地形算法**。审核人须以对应种子、实际覆盖和新版地图算法核验全部住宅、门口、通道、原室外居民位置、道路、水域、资源与农田；只有草地可作田，湿田须直接邻水，旱田及灌溉网络不能改变原湿度。不能核验则不得填 `site_checked`。塔可选 `tower_center/nw/ne/sw/se`（均以 `tower_` 开头）。待领取物生成过期槽位的已关闭订单，不扣租金；旧成交与流水保留。若仍有冻结、存疑补差、未结授权或已过期物品，在旧业务解决后重新停写导出，禁止直接编辑源 JSON。

## 3. 打包与隔离复核

```text
python tools/legacy_cutover.py plan staging --out final.json
python tools/legacy_cutover.py pack staging --approve SHA --out bundle
python tools/legacy_cutover.py verify bundle --approve SHA
psql -XqAt -v ON_ERROR_STOP=1 -d empty_frontier_copy -f bundle/import.sql -o baseline.jsonl
psql -XqAt -v ON_ERROR_STOP=1 -d empty_frontier_copy -f bundle/snapshot.sql -o current.jsonl
python tools/legacy_cutover.py verify bundle --approve SHA --baseline baseline.jsonl --current current.jsonl --live-objects restored_objects
```

`SHA` 为独立审核后保存的 `final.json` 的 `approval` 值。仅接受带 `report.json` 且 `verify` 成功的包。使用服务迁移代码初始化至 053（含 013 目录），禁用后台任务和对外入口；任何非种子业务数据都会阻止导入。先恢复并核验隔离对象副本。仅在 `psql` 成功提交后封存基线和审批摘要。SQL 在事务内屏蔽三类历史通知，保留旧未读记录，按显式 ID 重置序列。旧目录留档，新播种使用新版目录。核对 `report.json` 各项资金、物品及到期时间、补差来源、地块、批次数量与各表计数，原 ID 不变，订单映射见 `venues`。历史家具只保留在源档。重复转换相同输入产生同一结果，已导入库拒绝重入。`verify` 的全库快照用于比较导入后变更，不替代业务验收、独立库备份或对象恢复演练。

## 4. 故障回退

仅在**从未开放新写入**时使用。停服务、消费者和对象写入，重新从目标库生成 `current.jsonl` 并重新导出对象；不要复用先前快照。

```text
python tools/legacy_cutover.py rollback bundle --approve SHA --baseline baseline.jsonl --current current.jsonl --live-objects restored_objects --out rollback-review
```

该命令逐表比对行摘要、序列及对象，只输出旧档复核副本，不覆盖任何库。必须另行确认未开放新写、旧库游标和备份一致，再由运维切回原库和原服务。已开放写入、基线缺失、存在任何增量或数据库提交结果未知时，保留新旧库、WAL、对象版本及回执，进行逐笔反向核验或前向修复；禁止用旧备份抹掉新资产。

## 隔离回归验收

在本目录执行 `py -3 -B smoke_cutover.py 55873 ../../target/debug/town-service.exe`，端口换成本机临时 PostgreSQL 端口，确保 `psql` 在 PATH 且 `orca_test` 有建库权限。脚本用随机库名启动两个规则集，验证空日报、九块旧田、三楼画稿、对象字节、旧价格、补差、库存、货物领取归属及回滚保护。第二次导入预期被拒绝。合成对象仅验证字节一致性，不代表实际图像渲染或生产切换。
