<script setup lang="ts">
import { computed } from 'vue'
import type { SchemaNode } from '../../../src/api/reference-types'

const props = withDefaults(
  defineProps<{
    schema: SchemaNode
    depth?: number
  }>(),
  { depth: 0 },
)

const constraints = computed(() => props.schema.constraints ?? [])
const enumValues = computed(() => props.schema.enumValues ?? [])

const hasBranches = computed(() => {
  const schema = props.schema
  return (
    Boolean(schema.properties?.length) ||
    schema.additionalProperties !== undefined ||
    Boolean(schema.items) ||
    Boolean(schema.variants?.length)
  )
})

const hasSummary = computed(() => {
  const schema = props.schema
  return (
    Boolean(schema.recursive) ||
    Boolean(schema.title) ||
    Boolean(schema.type) ||
    Boolean(schema.format) ||
    Boolean(schema.nullable) ||
    enumValues.value.length > 0 ||
    schema.constValue !== undefined ||
    constraints.value.length > 0
  )
})

const isEmpty = computed(() => {
  const schema = props.schema
  return (
    !schema.ref &&
    !hasSummary.value &&
    !schema.description &&
    !hasBranches.value
  )
})
</script>

<template>
  <span v-if="schema.ref" class="schema-node schema-node--ref">
    <a
      class="schema-ref-link"
      :href="`#schema-${schema.ref}`"
      :aria-label="`跳转到 ${schema.ref} 的完整定义`"
    >
      <code>{{ schema.ref }}</code>
    </a>
    <span v-if="schema.recursive" class="schema-recursive">递归引用</span>
    <span v-if="schema.nullable" class="schema-nullable">可空</span>
    <code
      v-for="(constraint, index) in constraints"
      :key="`${index}-${constraint}`"
      class="schema-constraint"
    >{{ constraint }}</code>
    <span v-if="schema.description" class="schema-description">{{ schema.description }}</span>
  </span>

  <div v-else class="schema-node">
    <div v-if="hasSummary" class="schema-summary">
      <span v-if="schema.recursive" class="schema-recursive">递归引用</span>
      <span v-if="schema.title" class="schema-title">{{ schema.title }}</span>
      <span v-if="schema.type" class="schema-type">{{ schema.type }}</span>
      <span v-if="schema.format" class="schema-format">格式：{{ schema.format }}</span>
      <span v-if="schema.nullable" class="schema-nullable">可空</span>
      <span v-if="enumValues.length" class="schema-enum">
        <span class="schema-label">枚举：</span>
        <code v-for="(value, index) in enumValues" :key="index" class="schema-enum-value">{{ JSON.stringify(value) }}</code>
      </span>
      <span v-if="schema.constValue !== undefined" class="schema-const">
        <span class="schema-label">常量：</span>
        <code>{{ JSON.stringify(schema.constValue) }}</code>
      </span>
      <code
        v-for="(constraint, index) in constraints"
        :key="`${index}-${constraint}`"
        class="schema-constraint"
      >{{ constraint }}</code>
    </div>

    <p v-if="schema.description" class="schema-description">{{ schema.description }}</p>

    <ul v-if="hasBranches" class="schema-tree">
      <template v-if="schema.properties?.length">
        <li
          v-for="property in schema.properties"
          :key="property.name"
          class="schema-tree-item schema-property"
        >
          <div class="schema-field">
            <code class="schema-property-name">{{ property.name }}</code>
            <span class="schema-property-required">{{ property.required ? '必填' : '可选' }}</span>
            <SchemaView :schema="property.schema" :depth="depth + 1" />
          </div>
        </li>
      </template>

      <li
        v-if="typeof schema.additionalProperties === 'boolean'"
        class="schema-tree-item schema-additional"
      >
        <div class="schema-field">
          <span class="schema-label">额外属性</span>
          <code>{{ schema.additionalProperties ? '允许' : '不允许' }}</code>
        </div>
      </li>
      <li v-else-if="schema.additionalProperties" class="schema-tree-item schema-additional">
        <div class="schema-field">
          <span class="schema-label">额外属性</span>
          <SchemaView :schema="schema.additionalProperties" :depth="depth + 1" />
        </div>
      </li>

      <li v-if="schema.items" class="schema-tree-item schema-items">
        <div class="schema-field">
          <span class="schema-label">数组元素</span>
          <SchemaView :schema="schema.items" :depth="depth + 1" />
        </div>
      </li>

      <li
        v-for="variant in schema.variants"
        :key="`${variant.mode}-${variant.index}`"
        class="schema-tree-item schema-variant"
      >
        <div class="schema-field">
          <span class="schema-label">{{ variant.mode }} 选项 {{ variant.index + 1 }}</span>
          <SchemaView :schema="variant.schema" :depth="depth + 1" />
        </div>
      </li>
    </ul>

    <p v-if="isEmpty" class="schema-empty">任意值。</p>
  </div>
</template>

<style scoped>
.schema-node {
  min-width: 0;
  font-size: 0.9rem;
  line-height: 1.55;
}

.schema-node--ref {
  display: inline-flex;
  flex-wrap: wrap;
  gap: 0.2rem 0.5rem;
  align-items: baseline;
}

.schema-summary {
  display: inline-flex;
  flex-wrap: wrap;
  gap: 0.2rem 0.5rem;
  align-items: baseline;
}

.schema-ref-link {
  color: var(--vp-c-brand-1);
  font-weight: 600;
  text-decoration: underline;
  text-underline-offset: 2px;
}

.schema-ref-link code {
  padding: 0;
  background: none;
  color: inherit;
  font-weight: inherit;
}

.schema-ref-link:hover {
  color: var(--vp-c-brand-2);
}

.schema-ref-link:focus-visible {
  outline: 2px solid var(--vp-c-brand-1);
  outline-offset: 2px;
  border-radius: 2px;
}

.schema-type {
  font-weight: 600;
}

.schema-enum,
.schema-const {
  display: inline-flex;
  flex-wrap: wrap;
  gap: 0.25rem 0.4rem;
  align-items: baseline;
}

.schema-enum-value {
  padding: 0.05rem 0.35rem;
  border-radius: 4px;
  background: var(--vp-c-default-soft);
}

.schema-format,
.schema-recursive,
.schema-title,
.schema-label,
.schema-property-required {
  color: var(--vp-c-text-2);
  font-size: 0.82rem;
}

.schema-recursive,
.schema-nullable {
  color: var(--vp-c-warning-1);
}

.schema-nullable {
  font-size: 0.8rem;
  font-weight: 600;
}

.schema-constraint {
  padding: 0.02rem 0.3rem;
  border-radius: 4px;
  background: var(--vp-c-default-soft);
  color: var(--vp-c-text-2);
  font-size: 0.8rem;
}

.schema-description {
  margin: 0.2rem 0 0;
  color: var(--vp-c-text-2);
}

.schema-node--ref > .schema-description {
  margin: 0;
}

.schema-tree {
  margin: 0.3rem 0 0;
  padding: 0;
  list-style: none;
}

.schema-tree .schema-tree-item,
.schema-tree .schema-tree-item + .schema-tree-item {
  margin: 0;
  padding: 0.1rem 0 0.1rem 0.85rem;
}

.schema-tree-item {
  position: relative;
  min-width: 0;
}

.schema-tree-item::before {
  content: '';
  position: absolute;
  top: 0;
  bottom: 0;
  left: 0.15rem;
  border-left: 1px solid var(--vp-c-text-3);
}

.schema-tree-item:last-child::before {
  bottom: auto;
  height: 0.85em;
}

.schema-tree-item::after {
  content: '';
  position: absolute;
  top: 0.8em;
  left: 0.15rem;
  width: 0.55rem;
  border-top: 1px solid var(--vp-c-text-3);
}

.schema-field {
  display: flex;
  flex-wrap: wrap;
  gap: 0.15rem 0.5rem;
  align-items: baseline;
  min-width: 0;
}

.schema-field > .schema-node {
  display: contents;
}

.schema-field .schema-tree {
  flex: 1 1 100%;
}

.schema-field .schema-description {
  margin: 0;
}

.schema-property-name {
  font-weight: 600;
}

.schema-empty {
  margin: 0;
  color: var(--vp-c-text-2);
}
</style>
