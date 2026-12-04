# XFast Manager 2.0 — 全局 UI 架构与视觉规范

状态：已确认设计方向（2026-12-04）；实施待开始。本文件仅为设计，不代表功能已上线。
基线：dev e1faac480be9deb9c1531ae5c111fda1a8205083。用户已确认采用统一左侧栏方案，页面视觉以对话中最后一版 Scenery 概念图为准。以下尺寸为实施建议，可按实际窗口测试微调。

## 1. 目标与边界
- 以桌面管理工作台替代顶部多级导航；保留现有功能与业务语义，不把本次 UI 重构扩大成所有模块的业务重写。
- 全局 App Shell 一次建设，Scenery 2.0 首先迁移；其余页面逐步采用共享组件。
- Management 保持逻辑归属，Aircraft / Plugins / Navdata / Scenery 直接从统一侧栏打开。原 Management 顶部二级栏不再重复显示。
- 不新建通用 Map 功能；Scenery 内的 Coverage Map 是独立的领域视图，不改动现有即将移除的 Map 实现（AGENTS.md）。
- 默认明亮、克制、紧凑的桌面风格，支持深色模式、多语言及系统缩放。

## 2. 视觉基线（与已选草图一致）
下图是结构示意，不是实际截图；所有名称和数值均为示例。以侧栏、面包屑、标题与操作、4 个紧凑统计块、单行子视图、搜索筛选、平面表格、底部状态为固定视觉顺序。
```text
┌────────────────── XFast Manager ──────────────────────────── ─ □ × ┐
│ ┌ X-Plane 12 ▾ ┐ │ Management / Scenery                              │
│ │ Main install │ │ Scenery                             Scan Optimize │
│ └──────────────┘ │ Manage your scenery packages and load order.      │
│ ↓ Install        │ ┌ Packages ┐ ┌ Enabled ┐ ┌ Issues ┐ ┌ Updates ┐    │
│ MANAGEMENT       │ │   486    │ │   452   │ │   3    │ │   2     │    │
│   Aircraft       │ └──────────┘ └─────────┘ └────────┘ └─────────┘    │
│   Plugins        │ Library   Load order   Coverage map   Issues History│
│   Navdata        │ [Search name or ICAO...] [All types ▾] [Filters ▾] │
│ ▌ Scenery        │ ┌ Name ─────────────── Type ───── Status ─ Enabled┐│
│   Liveries       │ │ › Tokyo Haneda RJTT    Airport    Ready       ◉ ││
│   Lua Scripts    │ │ › X-WORLD Pro Asia     Regional   Ready       ◉ ││
│ TOOLS            │ │ › Beijing Capital     Airport    Missing lib ◉ ││
│   Flight Plans   │ │ › Ortho4XP Japan       Orthophoto Ready       ◉ ││
│   Gateway        │ │   OpenSceneryX         Library    Ready       ◉ ││
│   Health Check   │ │   Global Airports      Default    Ready       ◉ ││
│   …              │ └────────────────────────────────────────────────┘│
│ ⚙ Settings      │ ● INI synchronized           Auto-sort enabled    │
│   Feedback       │                                                     │
└───────────────────────────────────────────────────────────────────────┘
```

## 3. 导航与路由
基线源码 src/App.vue 现有 NavId、使用次数驱动的顶部溢出导航；src/main.ts 路由；src/views/Management.vue 的四个 availableTabs。新侧栏采用稳定顺序，不因访问频率而移动入口。完整入口如下（不仅限于草图中示例）：

| 侧栏组 | 入口 | 现有路由/迁移语义 |
|---|---|---|
| 主入口 | Install | / |
| Management | Aircraft | /management?tab=aircraft |
| Management | Plugins | /management?tab=plugin |
| Management | Navdata | /management?tab=navdata |
| Management | Scenery | /management?tab=scenery |
| Management | Liveries | /management/liveries |
| Management | Lua Scripts | /management/scripts |
| Management | CSL | /csl |
| Tools | Flight Plans | /flight-plans |
| Tools | Gateway | /gateway |
| Tools | Airport Flatten | /airport-flatten |
| Tools | Presets | /presets |
| Tools | Screenshots | /screenshots |
| Tools | Disk Usage | /disk-usage；Output Cleanup 为子页 |
| Tools | Health Check | /doctor |
| Tools | Activity | /activity |
| 底部固定 | Settings / Feedback | /settings /feedback |

/onboarding 保持独立无普通侧栏；/scenery、/log-analysis 等重定向继续有效。旧链接、快捷键、命令面板、Doctor badge、更新抽屉、赞助入口、窗口操作、全局通知、CLI 安装入口均不能因壳层改造失效。任务中心可聚合已有状态，不替换现有业务实现。Management 分组标题只负责折叠，保留其子路由状态。小窗口图标模式仍须让每个功能可达，可用分组浮层或菜单；键盘焦点清晰。选择新 XP 实例后页面必须显示明确的实例身份，不能沿用旧实例的选中项或任务结果。

## 4. 布局规格
参考窗口 1280×816 CSS px；侧栏展开约 210 px，折叠 60 px；顶端原生/现有窗口标题栏按平台保留，不叠加重复窗口控件。侧栏顶部为安装实例切换，导航区独立纵向滚动，底部 Settings/Feedback 固定；侧栏宽度切换记忆。建议 <1000 px 自动收起侧栏，保留用户手动覆盖；实际最小窗口依现有 Tauri 设置验证。主内容 padding 24 px（窄窗口 12–16 px），顶部标题 26–30 px，内容 13–14 px，辅助信息 11–12 px；列表行约 44 px（紧凑 36–40 px）。子视图只允许一行，窄窗使用同一导航菜单而非新增一层顶部栏。右详情面板约 300–360 px，默认关闭，窄窗改为抽屉；不压缩核心表格至无法阅读。面板与表格均允许单独滚动；页脚状态不遮挡最后一行。

## 5. Design Tokens（初始参考值）
| Token | Light | Dark（初始建议） |
|---|---|---|
| app background | #F8FAFC | #111827 |
| sidebar | #EDF1F5 | #17212D |
| surface | #FFFFFF | #1F2937 |
| table header | #F1F5F9 | #263443 |
| border | #E2E8F0 | #374151 |
| text primary | #0F172A | #F1F5F9 |
| text secondary | #475569 | #CBD5E1 |
| accent | #0891B2 | #22B8D5 |
| selected surface | #D5EAF1 | #164758 |
| success | #15803D | #86EFAC |
| warning | #B45309 | #FBBF24 |
| danger | #B91C1C | #FCA5A5 |

基准间距 4/8/12/16/24/32；普通按钮/输入圆角 6 px，面板 8 px。图标 16–20 px，同一线性图标风格。避免大渐变、大阴影、大面积强调色、每一行单独卡片。主按钮每个上下文最多一个，次操作中性；成功/警告/错误以图标+文字表达，不能仅靠颜色；主按钮文字与背景需通过 WCAG AA 对比测试，必要时加深青色。字号支持 OS 缩放、中文/德文等长文本，完整路径可复制，不靠悬停才能完成操作。

## 6. 共用交互组件
AppShell / NavigationSidebar / InstallationSwitcher / PageHeader / ViewTabs / StatStrip / DataTable / FilterBar / SelectionToolbar / DetailPanel / StatusBar / TaskCenter / ConfirmationDialog / EmptyState / InlineError。名称为设计建议，不是已存在代码。表格统一虚拟滚动、键盘导航、可选列、列宽、排序、筛选、空态；选择模式不设额外开启按钮。批量动作明确范围，筛选后全选指当前结果，跨页/跨筛选选择显示总数。失败保留用户输入，提供重试；高风险操作确认明确对象、影响及可恢复性。非破坏性成功使用简短 toast；长任务显示进度、取消可用性与所属 XP 实例；无任务则不展示冗长状态。

## 7. 迁移顺序
1. 建立 App Shell 与兼容路由，不改各业务页行为。
2. 迁移 Scenery 2.0，建立共享表格、详情和任务交互。
3. Aircraft/Plugins/Navdata 逐页迁移，再扩展到其余管理及工具页。
4. 逐步移除旧顶部导航与重复组件，只在等价功能全部验证后移除。
每阶段独立验收、独立回滚；不改变安装、更新、预设、快捷键等行为。布局及样式不是业务行为的来源。

## 8. 验收
- 所有现有入口可达，Management 无重复第二顶部栏，Scenery 最多一行局部视图导航。
- 与上述视觉结构一致；展开/收缩、长文本、100/125/150/200% 缩放和深色模式无溢出。
- Windows/macOS/Linux 按项目实际支持平台验证；系统标题栏、拖动、最小化、关闭、键盘导航均可用。
- 切换 XP 实例、后台安装、更新抽屉、快捷键、Doctor 徽标、onboarding、CLI、深链接及设置恢复均不退化。

相关： [Scenery 页面设计](02-scenery-ux.md)、[数据与事务](03-scenery-architecture.md)、[排序与识别](04-scenery-engine.md)、[实施与验收](05-delivery-and-test.md)。
