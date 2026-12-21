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

const isEmpty = computed(() => {
  const schema = props.schema
  return (
    !schema.ref &&
    !schema.recursive &&
    !schema.type &&
    !schema.format &&
    !schema.nullable &&
    !schema.title &&
    !schema.description &&
    !schema.enumValues?.length &&
    schema.constValue === undefined &&
    !schema.properties?.length &&
    schema.additionalProperties === undefined &&
    !schema.items &&
    !schema.variants?.length &&
    !schema.constraints?.length
  )
})
</script>

<template>
  <div class="schema-node">
    <div v-if="schema.ref || schema.type || schema.format || schema.nullable || schema.title" class="schema-summary">
      <code v-if="schema.ref" class="schema-ref">{{ schema.ref }}</code>
      <span v-if="schema.recursive" class="schema-recursive">递归引用</span>
      <span v-if="schema.title" class="schema-title">{{ schema.title }}</span>
      <span v-if="schema.type" class="schema-type">{{ schema.type }}</span>
      <span v-if="schema.format" class="schema-format">格式：{{ schema.format }}</span>
      <span v-if="schema.nullable" class="schema-nullable">可空</span>
    </div>

    <p v-if="schema.description" class="schema-description">{{ schema.description }}</p>

    <div v-if="schema.enumValues" class="schema-enum">
      <span class="schema-label">枚举：</span>
      <code v-for="(value, index) in schema.enumValues" :key="index" class="schema-enum-value">{{ JSON.stringify(value) }}</code>
    </div>

    <div v-if="schema.constValue !== undefined" class="schema-const">
      <span class="schema-label">常量：</span>
      <code>{{ JSON.stringify(schema.constValue) }}</code>
    </div>

    <template v-if="!schema.recursive">
      <ul v-if="schema.constraints?.length" class="schema-constraints">
        <li v-for="constraint in schema.constraints" :key="constraint"><code>{{ constraint }}</code></li>
      </ul>

      <div v-if="schema.properties?.length" class="schema-properties">
        <div v-for="property in schema.properties" :key="property.name" class="schema-property">
          <div class="schema-property-head">
            <code class="schema-property-name">{{ property.name }}</code>
            <span class="schema-property-required">{{ property.required ? '必填' : '可选' }}</span>
          </div>
          <SchemaView :schema="property.schema" :depth="depth + 1" />
        </div>
      </div>

      <div v-if="schema.additionalProperties !== undefined" class="schema-additional">
        <span class="schema-label">额外属性：</span>
        <template v-if="typeof schema.additionalProperties === 'boolean'">
          <code>{{ schema.additionalProperties ? '允许' : '不允许' }}</code>
        </template>
        <SchemaView v-else :schema="schema.additionalProperties" :depth="depth + 1" />
      </div>

      <div v-if="schema.items" class="schema-items">
        <div class="schema-label">数组元素</div>
        <SchemaView :schema="schema.items" :depth="depth + 1" />
      </div>

      <div v-if="schema.variants?.length" class="schema-variants">
        <div v-for="variant in schema.variants" :key="`${variant.mode}-${variant.index}`" class="schema-variant">
          <div class="schema-label">{{ variant.mode }} 选项 {{ variant.index + 1 }}</div>
          <SchemaView :schema="variant.schema" :depth="depth + 1" />
        </div>
      </div>
    </template>

    <p v-if="isEmpty" class="schema-empty">任意值。</p>
  </div>
</template>

<style scoped>
.schema-node {
  font-size: 0.9rem;
  line-height: 1.55;
}

.schema-summary {
  display: flex;
  flex-wrap: wrap;
  gap: 0.35rem 0.5rem;
  align-items: center;
}

.schema-ref,
.schema-type,
.schema-enum-value {
  padding: 0.05rem 0.35rem;
  border-radius: 4px;
  background: var(--vp-c-default-soft);
}

.schema-ref {
  color: var(--vp-c-brand-1);
  font-weight: 600;
}

.schema-type {
  font-weight: 600;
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

.schema-description {
  margin: 0.25rem 0 0.35rem;
  color: var(--vp-c-text-2);
}

.schema-enum,
.schema-const,
.schema-additional {
  display: flex;
  flex-wrap: wrap;
  gap: 0.35rem;
  align-items: center;
  margin-top: 0.25rem;
}

.schema-constraints {
  margin: 0.35rem 0 0;
  padding-left: 1.1rem;
}

.schema-constraints li {
  margin: 0.1rem 0;
}

.schema-properties,
.schema-items,
.schema-variants {
  margin-top: 0.45rem;
}

.schema-property,
.schema-variant,
.schema-items > .schema-node {
  margin-top: 0.35rem;
  padding-left: 0.65rem;
  border-left: 2px solid var(--vp-c-divider);
}

.schema-property-head {
  display: flex;
  flex-wrap: wrap;
  gap: 0.4rem;
  align-items: baseline;
}

.schema-property-name {
  font-weight: 600;
}

.schema-empty {
  margin: 0;
  color: var(--vp-c-text-2);
}
</style>
