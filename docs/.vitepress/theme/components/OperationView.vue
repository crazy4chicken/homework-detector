<script setup lang="ts">
import type { OperationView as OperationViewModel } from '../../../src/api/reference-types'
import SchemaView from './SchemaView.vue'

defineProps<{
  operation: OperationViewModel
}>()
</script>

<template>
  <article class="operation" :class="`operation-${operation.availability}`">
    <header class="operation-header">
      <div class="operation-identity">
        <span class="operation-method">{{ operation.method }}</span>
        <code class="operation-path">{{ operation.path }}</code>
      </div>
      <span class="operation-availability" :class="`availability-${operation.availability}`">
        {{
          operation.availability === 'live'
            ? '实时（live）'
            : '仅契约声明（contract-only）· 非实时，不可调用'
        }}
      </span>
    </header>

    <p class="operation-id">
      操作 ID：<code>{{ operation.operationId }}</code>
    </p>
    <p v-if="operation.summary" class="operation-summary">{{ operation.summary }}</p>
    <p v-if="operation.description" class="operation-description">{{ operation.description }}</p>
    <div v-if="operation.tags.length" class="operation-tags">
      <span class="field-label">标签：</span>
      <code v-for="tag in operation.tags" :key="tag">{{ tag }}</code>
    </div>

    <section class="operation-section">
      <h4>安全要求</h4>
      <p v-if="operation.security.length === 0" class="operation-muted">无（无需认证）。</p>
      <ul v-else class="operation-list">
        <li v-for="requirement in operation.security" :key="requirement.name">
          <code>{{ requirement.name }}</code>
          <template v-if="requirement.scopes.length">
            <span> 作用域：</span>
            <code v-for="scope in requirement.scopes" :key="scope">{{ scope }}</code>
          </template>
          <span v-else class="operation-muted">（未声明作用域）</span>
        </li>
      </ul>
    </section>

    <section class="operation-section">
      <h4>参数</h4>
      <p v-if="operation.parameters.length === 0" class="operation-muted">无。</p>
      <div v-else class="operation-parameters">
        <div
          v-for="parameter in operation.parameters"
          :key="`${parameter.location}-${parameter.name}`"
          class="operation-parameter"
        >
          <div class="operation-parameter-head">
            <code>{{ parameter.name }}</code>
            <span class="parameter-location">{{ parameter.location }}</span>
            <span class="parameter-required">{{ parameter.required ? '必填' : '可选' }}</span>
          </div>
          <p v-if="parameter.description" class="operation-description">{{ parameter.description }}</p>
          <SchemaView v-if="parameter.schema" :schema="parameter.schema" />
          <div v-if="parameter.content?.length" class="media-list">
            <div v-for="media in parameter.content" :key="media.mediaType" class="media-entry">
              <code class="media-type">{{ media.mediaType }}</code>
              <SchemaView v-if="media.schema" :schema="media.schema" />
            </div>
          </div>
        </div>
      </div>
    </section>

    <section class="operation-section">
      <h4>请求体</h4>
      <p v-if="!operation.requestBody" class="operation-muted">无。</p>
      <div v-else>
        <p v-if="operation.requestBody.description" class="operation-description">
          {{ operation.requestBody.description }}
        </p>
        <p class="request-required">
          <span class="field-label">必填：</span>
          {{ operation.requestBody.required ? '是' : '否' }}
        </p>
        <div v-if="operation.requestBody.content.length === 0" class="operation-muted">
          未声明请求体内容。
        </div>
        <div v-else class="media-list">
          <div v-for="media in operation.requestBody.content" :key="media.mediaType" class="media-entry">
            <code class="media-type">{{ media.mediaType }}</code>
            <SchemaView v-if="media.schema" :schema="media.schema" />
            <p v-else class="operation-muted">未声明 schema。</p>
          </div>
        </div>
      </div>
    </section>

    <section class="operation-section">
      <h4>响应</h4>
      <div v-for="response in operation.responses" :key="response.status" class="operation-response">
        <div class="operation-response-head">
          <span class="response-status" :class="{ 'response-status-error': response.isError }">
            {{ response.status }}
          </span>
          <span v-if="response.isError" class="response-error-label">错误响应</span>
          <span v-if="response.description" class="response-description">{{ response.description }}</span>
        </div>

        <div v-if="response.headers.length" class="response-headers">
          <div class="field-label">响应头</div>
          <div v-for="header in response.headers" :key="header.name" class="response-header">
            <div class="response-header-head">
              <code>{{ header.name }}</code>
              <span v-if="header.required" class="parameter-required">必填</span>
            </div>
            <p v-if="header.description" class="operation-description">{{ header.description }}</p>
            <SchemaView v-if="header.schema" :schema="header.schema" />
          </div>
        </div>

        <div v-if="response.content.length" class="media-list">
          <div v-for="media in response.content" :key="media.mediaType" class="media-entry">
            <code class="media-type">{{ media.mediaType }}</code>
            <SchemaView v-if="media.schema" :schema="media.schema" />
            <p v-else class="operation-muted">未声明 schema。</p>
          </div>
        </div>
        <p v-else class="operation-muted">未声明响应体。</p>
      </div>
    </section>
  </article>
</template>

<style scoped>
.operation {
  margin: 1.25rem 0;
  padding: 1rem 1.1rem;
  border: 1px solid var(--vp-c-divider);
  border-radius: 8px;
  background: var(--vp-c-bg-soft);
}

.operation-contract-only {
  border-left: 4px solid var(--vp-c-warning-1);
}

.operation-live {
  border-left: 4px solid var(--vp-c-green-1);
}

.operation-header {
  display: flex;
  flex-wrap: wrap;
  gap: 0.5rem 0.75rem;
  align-items: center;
  justify-content: space-between;
}

.operation-identity {
  display: flex;
  flex-wrap: wrap;
  gap: 0.5rem;
  align-items: center;
}

.operation-method {
  padding: 0.1rem 0.45rem;
  border-radius: 4px;
  background: var(--vp-c-brand-1);
  color: var(--vp-c-white);
  font-size: 0.78rem;
  font-weight: 700;
  letter-spacing: 0.03em;
}

.operation-path {
  font-weight: 600;
  word-break: break-word;
}

.operation-availability {
  font-size: 0.78rem;
  font-weight: 600;
  padding: 0.1rem 0.45rem;
  border-radius: 999px;
}

.availability-live {
  background: var(--vp-c-green-soft);
  color: var(--vp-c-green-1);
}

.availability-contract-only {
  background: var(--vp-c-warning-soft);
  color: var(--vp-c-warning-1);
}

.operation-id,
.operation-tags {
  margin: 0.45rem 0 0;
  font-size: 0.85rem;
  color: var(--vp-c-text-2);
}

.operation-tags code {
  margin-right: 0.35rem;
}

.operation-summary {
  margin: 0.65rem 0 0;
  font-weight: 600;
}

.operation-description {
  margin: 0.35rem 0;
  color: var(--vp-c-text-2);
}

.operation-section {
  margin-top: 1rem;
  padding-top: 0.75rem;
  border-top: 1px solid var(--vp-c-divider);
}

.operation-section h4 {
  margin: 0 0 0.45rem;
  font-size: 0.92rem;
}

.operation-muted,
.field-label,
.parameter-location,
.parameter-required,
.request-required {
  color: var(--vp-c-text-2);
  font-size: 0.85rem;
}

.operation-muted {
  margin: 0.2rem 0;
}

.operation-list {
  margin: 0;
  padding-left: 1.2rem;
}

.operation-parameter,
.operation-response,
.response-header {
  margin-top: 0.65rem;
  padding: 0.6rem 0.7rem;
  border: 1px solid var(--vp-c-divider);
  border-radius: 6px;
  background: var(--vp-c-bg);
}

.operation-parameter-head,
.operation-response-head,
.response-header-head {
  display: flex;
  flex-wrap: wrap;
  gap: 0.4rem 0.6rem;
  align-items: baseline;
}

.parameter-required {
  font-weight: 600;
}

.response-status {
  padding: 0.05rem 0.4rem;
  border-radius: 4px;
  background: var(--vp-c-default-soft);
  font-weight: 700;
  font-size: 0.82rem;
}

.response-status-error {
  background: var(--vp-c-danger-soft);
  color: var(--vp-c-danger-1);
}

.response-error-label {
  color: var(--vp-c-danger-1);
  font-size: 0.82rem;
  font-weight: 600;
}

.response-description {
  color: var(--vp-c-text-2);
  font-size: 0.88rem;
}

.response-headers {
  margin-top: 0.55rem;
}

.media-list {
  margin-top: 0.4rem;
}

.media-entry {
  margin-top: 0.45rem;
  padding: 0.5rem 0.6rem;
  border-radius: 6px;
  background: var(--vp-c-bg-soft);
}

.media-type {
  display: inline-block;
  margin-bottom: 0.3rem;
  font-size: 0.8rem;
  font-weight: 600;
}
</style>
