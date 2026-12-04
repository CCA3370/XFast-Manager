# Scenery 2.0 — 数据模型、状态与事务架构

状态：设计，待实施。全面重构地景前后端；复用经过验证的解析器、安装、更新等能力。参考 dev 基线 e1faac480be9deb9c1531ae5c111fda1a8205083 及现有 scenery_index、scenery_classifier、scenery_packs_manager、SceneryTab、scenery store。名称为建议，不是当前 API。

## 1. 基本原则
文件系统决定实体存在与可访问性；scenery_packs.ini 决定已应用的注册、加载顺序、启用状态；数据库仅为识别缓存、用户意图、产品/依赖模型、变更日志。任何扫描或 UI 读请求不得隐式覆盖 INI。自动模式的新增包排序须经显式后台事务，而非扫描副作用。目录状态与注册状态分别建模；缺失 INI、读取失败、损坏、外部更改、目录离线必须区分。

## 2. 领域模型
| 实体 | 主要字段和约束 |
|---|---|
| Installation | installationId、规范化根路径、平台、XP major、路径世代 generation；实例隔离 |
| Package | packageId、installationId、相对注册路径、原始路径拼写、目标真实路径、link kind、可访问状态、fingerprint；注册条目身份与物理目录身份分离 |
| PackageFacts | parserVersion、文件签名、apt/DSF/library/plugin 事实、纹理/地形标记、解析范围及错误、扫描时间 |
| Classification | packageId、capabilities[]、detectedPrimaryType、evidence[]、confidence enum、ruleVersion、userDisplayType override |
| Product | productId、installationId、厂商/系列/区域/版本（可空）、来源、置信度 |
| ProductMembership | packageId、productId、role、来源、人工覆盖；一包可服务多个产品，主归属唯一可选 |
| AirportRecord | packageId、airport identifier、实际 apt.dat 路径、记录定位/签名、名称、坐标及 flatten 状态 |
| TileCoverage | packageId、DSF 相对路径、SW lat/lon、role、完整性、证据；按 tile/role 建反向索引 |
| ResourceExport/Reference | packageId、虚拟路径、实际目标/引用来源、导出语义、区域/条件、解析状态 |
| RegistrationSnapshot | installationId、raw bytes/hash、encoding/newline、parsed lines、时间、revision；保留未知行 |
| OrderConstraint | installationId、stable packageId、关系/锚点、来源、强度、版本、用户覆盖、失效状态 |
| CustomGroup | 实例作用域、名称、成员与规则；只影响显示 |
| Diagnostic | 稳定问题 ID、相关包/机场/瓦片、证据、等级、置信度、ruleVersion、忽略状态 |
| ChangeSet / Journal | transactionId、installationId、base hash、意图、前后摘要、备份路径、阶段、结果、恢复信息 |

包 ID 不直接以可变文件夹名充当跨生命周期唯一标识。唯一约束至少包含实例+规范化注册路径；不同注册链接指向同一物理目标不得错误合并。重命名只有在可靠证据时迁移用户规则，否则作为新包并提示旧规则失效。未知或离线条目不可自动删除。系统 Global Airports 单独建模（XP11/XP12 形式及行为版本化），不得当普通可卸载目录。
旧 schema 的 category、original_category、enabled、sort_order 不直接当新事实来源；迁移保留可识别人工覆盖、锁、分组、预设，顺序和启停从 INI 读取。索引可重建，用户意图不能因重建丢失。

## 3. Rust 服务边界
- Discovery：枚举目录/链接/注册路径，识别新建、移除、变化、离线、无权限；无写入。
- FactScanner：快速指纹+深度解析，逐包失败隔离；支持取消，有限并发。
- Classification/ProductResolver：根据事实及版本规则生成解释，不写 INI。
- Registry：无损解析/序列化/比对 INI，支持未知行、注释、重复记录、路径形式与换行；解析错误需显式报告。
- OrderPlanner：纯输入→计划；输出规则解释、差异、未解决约束，不访问磁盘。
- Diagnostics：按快照计算依赖、覆盖、分类及顺序问题，复用 Health Check。
- MutationCoordinator：同实例写操作串行、乐观并发检查、文件事务、审计、恢复。
- QueryService：分页/虚拟表格数据、聚合地图、详情和事件增量，读接口无副作用。
- Integration：安装器、更新器、Gateway、flatten、预设及历史恢复通过同一 MutationCoordinator；不允许各模块单独写 INI。
路径处理保持 Windows 大小写与快捷方式/UNC 语义、macOS/Linux 符号链接/权限语义，保留原始注册拼写；检测循环链接，禁止越权递归及删除链接目标。

## 4. Vue/Pinia 状态设计
App Shell 管理路由与安装上下文；Scenery store 拆为实例快照、扫描任务、视图偏好、选择状态、待提交命令与历史查询，不在各视图复制数组作为另一权威顺序。Library、Load Order、Map、Issues、History 通过同一个查询快照读取；所有异步响应携带 installationId、generation、revision，丢弃过期响应。变更中可显示 pending，不得提前提交成功或永久覆盖已确认状态。事件按操作 ID 合并，重复提交幂等。禁止未确认的分类变更直接重写顺序。

建议逻辑接口（未来 Tauri IPC，非现有代码）：
- readSnapshot / queryPackages / queryProduct / queryCoverage / queryDiagnostics
- startScan(mode, installationId) / cancelScan(taskId)
- planMutation(baseRevision, intent) / commitMutation(planId, baseHash)
- readHistory / planRestore / commitRestore
- setUserRule、assignProduct 等元数据变更也使用明确命令；不把整个前端 entries 数组作为后端权威状态。

## 5. INI 事务协议
1. 获取实例内写锁；读取最新 raw bytes/hash，与计划 baseHash 对比。发现外部修改不静默覆盖：重新计算无冲突变更或暂停要求选择。X-Plane 正在运行时，安全起见延迟 INI 写入至关闭（设计默认，待实测平台检测能力）；明确提示。
2. 从真实 INI 与扫描快照验证目标存在、可访问、规则版本、系统条目、锁及路径；生成可解释 diff。对未知行与非目标条目保持无损；无变化则不写盘。
3. 写持久 journal（intent、base hash、expected after hash）；创建可验证的原文件备份，失败则停止。若 INI 原本不存在，记录 absent 状态；不得将不可读当不存在。
4. 同目录创建临时文件，写入并 flush/fsync，解析校验与预期相同；保持适用文件权限。写入前再次检查原 hash；平台适配原子替换，不使用先删后写。
5. 校验落盘文件和预期 hash；同步数据库索引与用户规则，标记 journal committed 并发事件。INI 和数据库不具备单一原子事务，必须使用持久 journal 恢复：重启按 before/after hash 判定未写、已写待同步或外部冲突，决不盲目回滚外部内容。
6. 历史恢复和 Undo 也是新事务，需检查当前 hash；如果后来有修改，预览三方差异或停止。自动事务与手动事务互斥；批量更新原子提交 INI，失败项和磁盘操作单独记录。
外部进程不受内部写锁约束，hash 检查不能消除所有竞态；检测到外部变化、共享/锁定文件时宁可停止。不能宣称全平台绝对无竞态。

## 6. 物理文件操作
INI 禁用/移除注册与删除磁盘文件区分。删除支持回收站或明确不可恢复确认，优先移除链接而非目标；共享库/其他产品引用显示影响。磁盘操作和 INI 不可能天然全原子，日志记录每个步骤；安装/更新复用现有原子安装、验证、回滚能力。不可恢复删除不能由 INI 历史恢复。批量 flatten 先按实际 apt.dat 分组，验证机场记录位置与文件指纹、备份后编辑，每文件独立结果；不按 folder+单 airport_id 猜测写入。

## 7. 扫描与性能
首次加载缓存，快速扫描目录存在、注册与关键文件指纹；深度扫描逐包按需解析，覆盖不完整显式标记。不要只依赖父目录 mtime；考虑嵌套 DSF/apt/library 改动、链接目标变化及规则版本失效。批量 DB 写入，使用索引；瓦片反向查询 O(实际命中)，不做无意义全包两两比较。世界级地图聚合，视口级瓦片/机场查询。磁盘大小按需计算，网络/外置盘超时及取消不误判删除。测试 500/2,000/10,000 包；具体性能预算见实施验收文档，目标非实测。

相关阅读：[识别与排序](04-scenery-engine.md)、[页面](02-scenery-ux.md)、[验收](05-delivery-and-test.md)。