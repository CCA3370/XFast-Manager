# XFast Manager 2.0 Design

**状态：设计阶段，2026-12-04。** 当前仅有文档，不代表已实施或发布。项目用户已授权把设计文档放入 dev 分支，明确禁止本轮修改代码。

## 已确认决策
- 整体 UI 使用统一可折叠左侧导航，视觉以本次讨论中最终侧栏 Scenery 草图为基线；移除原有两层顶部导航的重复结构。
- Scenery 仍归属 Management；直接由侧栏进入，不单独设一级功能区。页面内部 Library / Load order / Coverage map / Issues / History 仅一行。
- 地景前后端及数据层全面重构，核心目标是分类、排序准确性，UI 易用性和稳定性。
- 默认自动应用地景排序；保护人工调整和外部文件，低可信度或危险变更暂停，支持关闭自动排序。
- 产品自动识别，允许人工调整；正式建设地景覆盖地图，独立于现有即将移除的旧 Map。
- 先完成新壳层与 Scenery，其他模块逐步迁移，不重写无关业务逻辑。

## 文档目录
| 文档 | 内容 |
|---|---|
| [01-app-shell.md](01-app-shell.md) | 全局导航、完整现有路由映射、最终概念布局、设计 token 与共用组件 |
| [02-scenery-ux.md](02-scenery-ux.md) | 五个视图、交互、地图、异常与历史 |
| [03-scenery-architecture.md](03-scenery-architecture.md) | 数据实体、事实/意图分离、Rust/Vue 边界、事务、恢复 |
| [04-scenery-engine.md](04-scenery-engine.md) | 多属性识别、产品 profile、约束排序、诊断及官方参考 |
| [05-delivery-and-test.md](05-delivery-and-test.md) | 分阶段实施、迁移与完整回归验收 |
## 待实施验证/设计默认
以下为设计者提出的暂定默认，不视作用户已逐项确认：Library 按产品分组、手动移动记忆相对约束、启停和手动移动即时提交并可撤销、XP11/12 保留现有支持；具体窗口断点、色值与性能预算需测试校准。高风险自动重排门槛需真实数据校准；底图技术/许可、产品规则逐版本核验、数据库迁移与平台原子写入能力待实施阶段验证。
## 现状依据
设计基线 dev e1faac480be9deb9c1531ae5c111fda1a8205083。读取 src/App.vue、src/main.ts、src/views/Management.vue；上一轮默认分支的 SceneryTab、SceneryEntryCard、stores/scenery、scenery_classifier、scenery_index、scenery_packs_manager、数据库实体，以及 #262/#291/#315/#317/#318 等反馈。历史反馈不代表当前仍存在；实施前以 dev 最新代码和测试结果重新确认。
## 使用方式
实施前先阅读本页与相关领域文档；若文档之间发生冲突，以已确认决策、文件安全、真实 INI 和用户控制权为优先。对未确认默认可按实际测试调整并记录决策，不能当作发布承诺。未得到代码实施授权前不得修改源码或项目配置。遵守 AGENTS.md，不接触现有 Map 实现，不为未发布的设计更新 CHANGELOG。
