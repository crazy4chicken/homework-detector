export type Availability = 'live' | 'contract-only'

export interface SchemaNode {
  ref?: string
  recursive?: boolean
  type?: string
  format?: string
  nullable?: boolean
  title?: string
  description?: string
  enumValues?: Array<string | number | boolean | null>
  constValue?: string | number | boolean | null
  properties?: SchemaProperty[]
  additionalProperties?: boolean | SchemaNode
  items?: SchemaNode
  variants?: SchemaVariant[]
  constraints?: string[]
}

export interface SchemaProperty {
  name: string
  required: boolean
  schema: SchemaNode
}

export interface SchemaVariant {
  mode: 'oneOf' | 'anyOf' | 'allOf'
  index: number
  schema: SchemaNode
}

export interface MediaSchema {
  mediaType: string
  schema?: SchemaNode
}

export interface ParameterView {
  name: string
  location: string
  required: boolean
  description?: string
  schema?: SchemaNode
  content?: MediaSchema[]
}

export interface HeaderView {
  name: string
  description?: string
  required?: boolean
  schema?: SchemaNode
}

export interface RequestBodyView {
  description?: string
  required: boolean
  content: MediaSchema[]
}

export interface ResponseView {
  status: string
  description?: string
  isError: boolean
  headers: HeaderView[]
  content: MediaSchema[]
}

export interface SecurityRequirementView {
  name: string
  scopes: string[]
}

export interface OperationView {
  operationId: string
  method: string
  path: string
  availability: Availability
  summary?: string
  description?: string
  tags: string[]
  security: SecurityRequirementView[]
  parameters: ParameterView[]
  requestBody?: RequestBodyView
  responses: ResponseView[]
}

export interface SchemaDefinitionView {
  name: string
  schema: SchemaNode
}

export interface SecuritySchemeView {
  name: string
  type?: string
  scheme?: string
  bearerFormat?: string
  description?: string
}

export interface ApiReferenceModel {
  info: {
    title: string
    version: string
    description?: string
  }
  openapiVersion: string
  liveOperations: OperationView[]
  contractOnlyOperations: OperationView[]
  schemas: SchemaDefinitionView[]
  securitySchemes: SecuritySchemeView[]
}
