<script setup lang="ts">
import type { ApiReferenceModel } from '../../../src/api/reference-types'
import OperationView from './OperationView.vue'
import SchemaView from './SchemaView.vue'

defineProps<{
  reference: ApiReferenceModel
}>()
</script>

<template>
  <div class="api-reference">
    <section class="api-info">
      <p class="api-version-line">
        OpenAPI 版本 <code>{{ reference.openapiVersion }}</code>
      </p>
      <p class="api-document-line">
        <strong>{{ reference.info.title }}</strong>
        版本 <code>{{ reference.info.version }}</code>
      </p>
      <p v-if="reference.info.description" class="api-description">
        {{ reference.info.description }}
      </p>
      <p class="api-note">
        本页内容由服务端 OpenAPI 契约自动生成，仅用于查阅，不会发起实时 API 请求。
      </p>
    </section>

    <section class="api-section">
      <h2 id="live-operations">实时（live）公开操作（{{ reference.liveOperations.length }}）</h2>
      <p>以下操作是服务端唯一实时提供的操作，均无需认证，并使用同源相对路径。</p>
      <OperationView
        v-for="operation in reference.liveOperations"
        :key="operation.operationId"
        :operation="operation"
      />
    </section>

    <section class="api-section">
      <h2 id="contract-only-operations">
        仅契约声明（contract-only）异步操作（{{ reference.contractOnlyOperations.length }}）
      </h2>
      <p>
        这些异步操作仅作为契约声明，属于非实时操作，不提供服务、不模拟、不可调用；此处仅用于展示契约内容。
      </p>
      <OperationView
        v-for="operation in reference.contractOnlyOperations"
        :key="operation.operationId"
        :operation="operation"
      />
    </section>

    <section v-if="reference.securitySchemes.length" class="api-section">
      <h2 id="security-schemes">安全方案</h2>
      <div v-for="scheme in reference.securitySchemes" :key="scheme.name" class="security-scheme">
        <h3><code>{{ scheme.name }}</code></h3>
        <p v-if="scheme.type" class="api-scheme-meta">类型：<code>{{ scheme.type }}</code></p>
        <p v-if="scheme.scheme" class="api-scheme-meta">认证方案：<code>{{ scheme.scheme }}</code></p>
        <p v-if="scheme.bearerFormat" class="api-scheme-meta">
          Bearer 格式：<code>{{ scheme.bearerFormat }}</code>
        </p>
        <p v-if="scheme.description">{{ scheme.description }}</p>
      </div>
    </section>

    <section class="api-section">
      <h2 id="schemas">数据结构定义（schemas，{{ reference.schemas.length }}）</h2>
      <p>生成的 OpenAPI 3.1 文档中定义的全部 schema 定义。</p>
      <div
        v-for="definition in reference.schemas"
        :id="`schema-${definition.name}`"
        :key="definition.name"
        class="schema-definition"
      >
        <div class="schema-definition-name" role="heading" aria-level="3">
          <code>{{ definition.name }}</code>
        </div>
        <SchemaView :schema="definition.schema" />
      </div>
    </section>
  </div>
</template>

<style scoped>
.api-reference {
  margin-top: 1.5rem;
}

.api-info {
  padding: 0.9rem 1rem;
  border: 1px solid var(--vp-c-divider);
  border-radius: 8px;
  background: var(--vp-c-bg-soft);
}

.api-info p {
  margin: 0.25rem 0;
}

.api-version-line,
.api-note,
.api-description {
  color: var(--vp-c-text-2);
}

.api-section {
  margin-top: 2rem;
}

.security-scheme {
  margin-top: 1rem;
  padding: 0.85rem 1rem;
  border: 1px solid var(--vp-c-divider);
  border-radius: 8px;
  background: var(--vp-c-bg-soft);
}

.schema-definition {
  margin-top: 0.65rem;
  padding: 0.45rem 0.5rem;
  border-radius: 6px;
  scroll-margin-top: 5rem;
}

.schema-definition + .schema-definition {
  border-top: 1px solid var(--vp-c-divider);
}

.schema-definition:target {
  background: var(--vp-c-brand-soft);
}

.security-scheme h3 {
  margin: 0 0 0.4rem;
}

.schema-definition-name {
  margin: 0 0 0.3rem;
  font-size: 0.95rem;
  font-weight: 600;
}

.api-scheme-meta {
  margin: 0.15rem 0;
  color: var(--vp-c-text-2);
}
</style>
