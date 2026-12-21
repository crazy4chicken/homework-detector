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
      <h3 :id="`operation-${operation.operationId}`" class="operation-heading" tabindex="-1">
        <span class="operation-method">{{ operation.method }}</span>{{ ' ' }}<code class="operation-path">{{ operation.path }}</code>
      </h3>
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
      <div v-else class="operation-rows">
        <div
          v-for="parameter in operation.parameters"
          :key="`${parameter.location}-${parameter.name}`"
          class="parameter-row"
        >
          <div class="row-head">
            <code>{{ parameter.name }}</code>
            <span class="parameter-location">{{ parameter.location }}</span>
            <span class="parameter-required">{{ parameter.required ? '必填' : '可选' }}</span>
            <SchemaView v-if="parameter.schema" :schema="parameter.schema" />
          </div>
          <p v-if="parameter.description" class="row-description">{{ parameter.description }}</p>
          <div v-if="parameter.content?.length" class="media-list">
            <div v-for="media in parameter.content" :key="media.mediaType" class="media-row">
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
      <div v-else class="request-body">
        <p v-if="operation.requestBody.description" class="row-description">
          {{ operation.requestBody.description }}
        </p>
        <p class="request-required">
          <span class="field-label">必填：</span>
          {{ operation.requestBody.required ? '是' : '否' }}
        </p>
        <p v-if="operation.requestBody.content.length === 0" class="operation-muted">
          未声明请求体内容。
        </p>
        <div v-else class="media-list">
          <div v-for="media in operation.requestBody.content" :key="media.mediaType" class="media-row">
            <code class="media-type">{{ media.mediaType }}</code>
            <SchemaView v-if="media.schema" :schema="media.schema" />
            <p v-else class="operation-muted">未声明 schema。</p>
          </div>
        </div>
      </div>
    </section>

    <section class="operation-section">
      <h4>响应</h4>
      <div v-for="response in operation.responses" :key="response.status" class="response-row">
        <div class="row-head">
          <span class="response-status" :class="{ 'response-status-error': response.isError }">
            {{ response.status }}
          </span>
          <span v-if="response.isError" class="response-error-label">错误响应</span>
          <span v-if="response.description" class="response-description">{{ response.description }}</span>
        </div>

        <div v-if="response.headers.length" class="response-headers">
          <div class="field-label">响应头</div>
          <div v-for="header in response.headers" :key="header.name" class="response-header-row">
            <div class="row-head">
              <code>{{ header.name }}</code>
              <span v-if="header.required" class="parameter-required">必填</span>
              <span v-if="header.description" class="response-description">{{ header.description }}</span>
            </div>
            <SchemaView v-if="header.schema" :schema="header.schema" />
          </div>
        </div>

        <div v-if="response.content.length" class="media-list">
          <div v-for="media in response.content" :key="media.mediaType" class="media-row">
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
  margin: 1rem 0;
  padding: 0.85rem 1rem;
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

.operation-heading {
  display: flex;
  flex-wrap: wrap;
  gap: 0.5rem;
  align-items: center;
  margin: 0;
  font-size: 1rem;
  font-weight: 600;
  line-height: 1.5;
  letter-spacing: normal;
  scroll-margin-top: 80px;
}

@media (min-width: 960px) {
  .operation-heading {
    scroll-margin-top: calc(var(--vp-nav-height) + 64px);
  }
}

@media (min-width: 1280px) {
  .operation-heading {
    scroll-margin-top: calc(var(--vp-nav-height) + 16px);
  }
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
  overflow-wrap: anywhere;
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
  margin: 0.4rem 0 0;
  font-size: 0.85rem;
  color: var(--vp-c-text-2);
}

.operation-tags code {
  margin-right: 0.35rem;
}

.operation-summary {
  margin: 0.55rem 0 0;
  font-weight: 600;
}

.operation-description,
.row-description {
  margin: 0.3rem 0 0;
  color: var(--vp-c-text-2);
  font-size: 0.88rem;
  overflow-wrap: anywhere;
}

.operation-section {
  margin-top: 0.85rem;
  padding-top: 0.6rem;
  border-top: 1px solid var(--vp-c-divider);
}

.operation-section h4 {
  margin: 0 0 0.35rem;
  font-size: 0.92rem;
}

.operation-muted,
.field-label,
.parameter-location,
.parameter-required,
.request-required {
  color: var(--vp-c-text-2);
  font-size: 0.82rem;
}

.operation-muted {
  margin: 0.2rem 0;
}

.operation-list {
  margin: 0;
  padding-left: 1.2rem;
}

.operation-rows,
.media-list,
.response-headers {
  display: flex;
  flex-direction: column;
  min-width: 0;
}

.parameter-row,
.response-row,
.media-row,
.response-header-row {
  padding: 0.4rem 0;
  border-top: 1px solid var(--vp-c-divider);
  min-width: 0;
}

.media-row {
  display: flex;
  flex-wrap: wrap;
  gap: 0.2rem 0.5rem;
  align-items: baseline;
}

.operation-rows > .parameter-row:first-child,
.media-list > .media-row:first-child,
.response-headers > .response-header-row:first-child {
  border-top: none;
}

.row-head {
  display: flex;
  flex-wrap: wrap;
  gap: 0.3rem 0.55rem;
  align-items: baseline;
  min-width: 0;
}

.row-head :deep(.schema-node) {
  min-width: 0;
  max-width: 100%;
}

.row-head code {
  word-break: break-word;
  overflow-wrap: anywhere;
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
  font-size: 0.86rem;
  overflow-wrap: anywhere;
}

.response-headers {
  margin-top: 0.25rem;
}

.request-body {
  min-width: 0;
}

.media-type {
  display: inline-block;
  margin-bottom: 0;
  font-size: 0.8rem;
  font-weight: 600;
  overflow-wrap: anywhere;
}

@media (max-width: 640px) {
  .operation {
    padding: 0.75rem 0.8rem;
  }
}
</style>

<style>
a.outline-link[href^="#operation-"] {
  white-space: normal;
  overflow: visible;
  text-overflow: clip;
  overflow-wrap: anywhere;
  word-break: break-word;
  font-size: 12px;
  line-height: 1.4;
  padding-top: 5px;
  padding-bottom: 5px;
}
</style>
