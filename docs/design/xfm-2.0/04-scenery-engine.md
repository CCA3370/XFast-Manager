# Scenery 2.0 — 识别、产品规则、排序和诊断

状态：设计，待实施。用户确认：默认自动应用；自动产品识别并允许手工调整。不要以继续堆叠厂商硬编码作为主要方案。

## 1. 识别输出
保留事实、推断、显示和加载规则四个层次。一个包可同时拥有 airport、overlay、base mesh、library exports、orthophoto、scenery plugin 等属性。主显示分类服务用户浏览，不是全局排序键。
- 在注册根目录检查 Earth nav data、library.txt、插件及直接可用文件结构；区分 demo/选项/备份中的嵌套机场，不能把它们当实际活动机场。
- 对实际 DSF 收集 tile、overlay/base 属性与必要资源定义；不能仅用第一份 DSF 推断全包，混合类型和解析失败须保留。文件名、纹理数量只能辅助推断；orthophoto 可以是 overlay 或 base mesh。
- apt.dat 支持多机场、实际文件路径与记录定位；无 ICAO 的合法标识仍可检索。
- library.txt 存在不代表纯库；解析 EXPORT 等语义与区域/条件，缺失、不可读、未完整扫描三者区分。
- 分类优先级：用户显示覆盖 > 可信版本化产品 profile > 内容证据 > 名称启发式；真实内容属性不可由人工显示分类抹除。用户排序覆盖独立。
- confidence = confirmed（结构证据或可信明确匹配）/ inferred（有限证据）/ unknown（无法确认）/ conflicting（证据矛盾）。不使用任意百分比。

## 2. 产品识别与规则库
Profile 建议包含 schemaVersion、profileId、revision、vendor、family、edition、versionRange、XP version、区域、组件匹配、排除模式、证据要求、角色、相对排序约束、来源文档、测试 fixture。产品身份可由安装记录、可信 manifest、文件结构、厂商命名组合确认。不要仅因共享前缀或相同 ICAO 合并产品；用户归组优先并持久化。共享库可被多个产品引用，不能被自动批量删除或禁用。
初始覆盖：simHeaven X-WORLD legacy/Pro（含 1.3 及多位层号；按实际版本手册，绝不假定所有版本层数或规则相同）、DarkBlue、XPME、Ortho4XP、AutoOrtho、Orbx TrueEarth、SAM/Lines3D，以及有可靠规则来源的机场厂商。现有硬编码逐一提取、用 fixture 验证，未经确认的规则降级为建议。厂商 profile 不能覆盖明确的用户排序意图而无提示。规则更新版本固定、可回退；远程规则仅为后续候选，若实施需校验签名/完整性、限制 schema、禁止执行任意代码和静默重排。
参考现有反馈 #315（Pro 04-regions 错分）、#291（关闭自动排序）、#262（未识别包与著名产品排序）；已有修复也纳入回归集。

## 3. 约束排序
以实际 INI 为基线，高优先级在前。规则图节点为注册条目（含禁用项和系统条目），有向边 A→B 表示 A 应位于 B 前。约束分层：
- 模拟器安全约束：版本对应的注册语法、系统条目有效性；已知自定义机场优先于 Global Airports、Global Airports 优先于 base mesh 是正常推荐关系，不把用户可手工设置的顺序误当语法错误。
- 厂商明确约束：特定产品组件关系、区域与版本；有来源和证据才用于自动应用。
- 用户约束：相对前后、固定位置、禁止自动移动；默认尊重手工调整，检测矛盾并要求用户决定。
- 软约束：一般角色优先级、覆盖范围、保留既有相对顺序；仅明确需要时移动。
常见顺序参考：特殊高优先级组件、自定义机场、Global Airports、区域/普通 overlay、机场专用 mesh、通用 base mesh；资源库位置根据实际 export/override 和厂商说明而定。不是严格全局分类序列；混合包、同区域专用 mesh、厂商例外需专项规则。禁用项保留注册位置；仅按启用状态计算实际风险，不无意义挪动禁用项。

### 求解过程
1. 读取 INI 快照和当前扫描 revision，标记未知/不可访问/人工锁定条目为受保护锚点。
2. 生成明确约束，去重并附带 rule ID、证据、来源和解释；仅对相关包生成边，避免对每对无关包建边。
3. 对强约束图做环检测；输出具体循环路径与规则来源。固定绝对位置与关系边冲突同样检测。不得任意丢弃强约束或解锁。
4. 在满足强约束和锚点的可行空间做稳定拓扑排序，优先保留原始相对顺序；软约束按明确优先级、置信度和稳定成本求解。稳定 Kahn 仅保证可重复，不能宣称全局最少移动；可选择局部修正以减少 diff。相同输入/规则版本/快照必须产生相同结果。
5. 未知新包优先保留 X-Plane 已登记位置；尚未注册的未知包明确标为待确认，使用保守注册策略，不宣称其安全顺序已识别。既有未知条目不因分类未知移到末尾。
6. 输出计划：每条移动前后位置、原因、未变更包数、未满足软约束及风险；预览/提交均使用同一个计划 ID+base hash。
7. 提交后重新读文件，确认顺序、启停、系统条目、约束及无损行；第二次排序应无 diff。
图求解复杂度受边规模影响，类别规则可通过分层/虚拟节点表达但不能丢失单包例外；真实性能通过 fixture 压测。

### 默认自动模式
| 触发 | 行为 |
|---|---|
| 安装 | 仅新包及必须关联的组件增量插入 |
| 更新 | 保留原位；角色或组件变化才重新规划 |
| 外部发现 | 读取真实 INI，确认扫描完整，独立事务增量排序 |
| 删除 | 清理明确移除的注册；不重排无关包 |
| 打开/刷新 | 读取与诊断；不无条件全局重排 |
| 手工移动 | 提议持久相对约束；明确可锁定/释放 |
| Optimize order | 全量规划；低风险自动提交 |
| 关闭自动排序 | 不后台排序；手动编辑仍可用 |

自动应用风险门槛：仅可信规则、可访问完整目标、无强约束冲突、无外部 hash 差异且能备份恢复。若需要大量重排、跨用户锚点、影响未知项或规则歧义，则停止相关变更并说明原因；其他不相干、可证明独立的变更可单独规划。初始建议全量重排高风险阈值为既有包移动 >10% 或 >25 个（任一触发）；需真实数据校准，不阻挡用户明确审查后的操作。无变更不写文件。自动模式成功提供 Undo；手动模式不因诊断修改文件。
手动高级操作允许用户选择有风险的加载顺序（明确告警），不能生成非法注册、越权写路径或违反文件安全约束。

## 4. 依赖与覆盖诊断
库依赖由虚拟路径引用对照实际 export 与默认库，考虑启停、EXPORT_EXCLUDE、区域条件及变体；只在可确定时判缺失，条件未求值或扫描不完整显示未验证。库名称下载链接仅为建议，不当作资源存在证明。区分本地相对引用、虚拟路径、默认资源。支持同一虚拟资源的多个候选提供者，不只保存一个名称→库映射。
机场：按活动机场记录标识聚合，第三方高于 Global Airports 是正常覆盖；多个第三方同标识标为潜在冲突，而非自动删除。实际渲染/排除区可能改变效果。
瓦片：每个 DSF 的角色分别识别。多个 base mesh 覆盖同瓦片时，按启用和优先级推断选中的 mesh，较低优先 mesh 被覆盖并可能导致下方 overlay 不生效；专用机场 mesh 优先于普通 mesh 可能完全符合预期；普通 overlay 共享瓦片不等于冲突。orthophoto 是否为 base 或 draped overlay 不可混淆。地图展示静态推断及不确定性，不保证最终模拟器画面。
每条诊断含来源规则、证据、严重性、影响、处理建议、忽略语义；Health Check 复用。

## 5. 官方资料（实施时按 XP/产品版本核实）
- Laminar: [Prioritizing Scenery and Exclusion Zones](https://developer.x-plane.com/2014/09/prioritizing-scenery-and-exclusion-zones/)
- Laminar: [Scenery Packs - the New Rules](https://developer.x-plane.com/2012/09/scenery-packs-the-new-rules/)
- Laminar: [Scenery Development Documentation](https://developer.x-plane.com/docs/scenery/)
- Laminar: [Library file format](https://developer.x-plane.com/?article=library-library-txt-file-format-specification)
- Laminar: [Scenery System for MSFS Developers](https://developer.x-plane.com/article/scenery-system-for-msfs-developers/)
- simHeaven: [X-WORLD Pro v1.3 发布与手册入口](https://simheaven.com/x-world-pro-v1-3-is-now-available/)
本文件定义规则机制，并未完成逐厂商手册核验，不应将示例直接转成未经测试的固定规则。