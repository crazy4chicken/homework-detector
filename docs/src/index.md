---
layout: home
hero:
  name: 作业相似度审查
  text: 面向文本与代码作业的证据化抄袭风险审查
  tagline: 相似度不能证明抄袭。评分仅用于支持授权人工审查，不构成结论。
  actions:
    - theme: brand
      text: 阅读概览
      link: /guide/overview
    - theme: alt
      text: 公开 API 参考
      link: /api/
features:
  - title: 面向授权审查者
    details: 系统使用共享编码器、感知 cohort 的比较与可核查证据，辅助审查学生提交物中的抄袭风险。访问仅限授权审查者。
  - title: 证明边界
    details: 相似度不能证明抄袭。评分只是审查证据，不能证明违规，也不能作为自动处分的依据。
  - title: 人工决定后果
    details: 由授权人员决定后续处理。审查者需检查匹配片段、相似度依据、替代解释与覆盖范围说明后，再记录建议性处置。
  - title: 如实呈现覆盖与不确定性
    details: 候选模式运行会将部分配对保留为未评估，且不会将其报告为低风险。小规模 cohort 与未校准领域会明确显示限制说明，而不是隐藏的置信度。
  - title: 公开数据集与范围
    details: 训练、评估与演示只使用公开数据集；公开提交内容、证据摘录、内容哈希与偏移可提交和展示。访问仍限授权审查者，并受 assignment 与 cohort 范围约束。
  - title: 文档范围
    details: 本站说明相关概念、责任使用边界以及由服务端拥有的公开 API 参考，不提供 API 客户端，也不发起 API 请求。
---

## 从这里开始

- [概览与工作流程](/guide/overview) — 提交物、cohort、覆盖范围与审查证据如何衔接。
- [责任使用与限制](/guide/responsible-use) — 证明边界、人工权限、公开数据集与必须保持可见的限制。
- [公开 API 参考](/api/) — 由服务端 OpenAPI 3.1 标准输出生成，以统一的接口操作列表呈现服务端定义的契约。
