---
title: 公开 API 参考
outline: [2, 3]
---

<script setup>
import { data as api } from './reference.data'
</script>

# 公开 API 参考

本页内容根据服务端 `export-openapi` 生成的 OpenAPI 3.1 契约自动更新，展示当前可用的实时操作，以及尚仅作契约声明的异步操作。

当前实时可用的操作只有两个：

- `GET /api/v1/health`：返回 `{"status":"ok"}`。
- `GET /api/v1/openapi.json`：返回当前生成的 OpenAPI 3.1 文档。

其余六个异步操作仅作契约声明，非实时，当前不提供服务、不可调用。它们在此列出以便查阅接口约定，不代表已经可用。

<ApiReference :reference="api" />
