import type {
  ApiReferenceModel,
  Availability,
  HeaderView,
  MediaSchema,
  OperationView,
  ParameterView,
  RequestBodyView,
  ResponseView,
  SchemaDefinitionView,
  SchemaNode,
  SchemaProperty,
  SchemaVariant,
  SecurityRequirementView,
  SecuritySchemeView,
} from './reference-types'

type JsonObject = Record<string, unknown>

const HTTP_METHODS: Record<string, true> = {
  get: true,
  post: true,
  put: true,
  patch: true,
  delete: true,
  head: true,
  options: true,
  trace: true,
}

const EXPECTED_OPERATIONS = [
  ['getHealth', 'GET', '/api/v1/health', 'live'],
  ['getOpenApiDocument', 'GET', '/api/v1/openapi.json', 'live'],
  ['createRun', 'POST', '/api/v1/runs', 'contract-only'],
  ['getRun', 'GET', '/api/v1/runs/{run_id}', 'contract-only'],
  ['getRunCoverage', 'GET', '/api/v1/runs/{run_id}/coverage', 'contract-only'],
  ['listRunPairs', 'GET', '/api/v1/runs/{run_id}/pairs', 'contract-only'],
  ['getRunPair', 'GET', '/api/v1/runs/{run_id}/pairs/{pair_id}', 'contract-only'],
  ['createPairReview', 'POST', '/api/v1/runs/{run_id}/pairs/{pair_id}/reviews', 'contract-only'],
] as const

const CONSTRAINT_KEYS = [
  'pattern',
  'minLength',
  'maxLength',
  'minimum',
  'maximum',
  'exclusiveMinimum',
  'exclusiveMaximum',
  'multipleOf',
  'minItems',
  'maxItems',
  'minProperties',
  'maxProperties',
  'uniqueItems',
  'default',
  'example',
  'examples',
  'readOnly',
  'writeOnly',
  'deprecated',
  'contentEncoding',
  'contentMediaType',
] as const

function isObject(value: unknown): value is JsonObject {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function expectObject(value: unknown, label: string): JsonObject {
  if (!isObject(value)) {
    throw new Error(`Invalid OpenAPI 3.1 document: ${label} must be an object`)
  }
  return value
}

function expectString(value: unknown, label: string): string {
  if (typeof value !== 'string' || value.length === 0) {
    throw new Error(`Invalid OpenAPI 3.1 document: ${label} must be a non-empty string`)
  }
  return value
}

function resolvePointer(document: JsonObject, ref: string): unknown {
  if (!ref.startsWith('#/')) {
    throw new Error(`Invalid OpenAPI 3.1 document: unsupported $ref "${ref}"`)
  }
  let current: unknown = document
  for (const segment of ref.slice(2).split('/')) {
    const key = segment.replace(/~1/g, '/').replace(/~0/g, '~')
    if (!isObject(current) || !(key in current)) {
      throw new Error(`Invalid OpenAPI 3.1 document: unresolved $ref "${ref}"`)
    }
    current = current[key]
  }
  return current
}

function dereference(document: JsonObject, value: unknown): unknown {
  let current = value
  const seen = new Set<string>()
  while (isObject(current) && typeof current.$ref === 'string') {
    const ref = current.$ref
    if (seen.has(ref)) {
      throw new Error(`Invalid OpenAPI 3.1 document: cyclic $ref chain at "${ref}"`)
    }
    seen.add(ref)
    current = resolvePointer(document, ref)
  }
  return current
}

function schemaRefName(ref: string): string {
  const last = ref.split('/').pop()
  if (!last) return ref
  const decoded = last.replace(/~1/g, '/').replace(/~0/g, '~')
  return decoded.length > 0 ? decoded : ref
}

function directSchemaComponentName(ref: string): string | undefined {
  const prefix = '#/components/schemas/'
  if (!ref.startsWith(prefix)) return undefined
  const segment = ref.slice(prefix.length)
  if (segment.length === 0 || segment.includes('/')) return undefined
  return segment.replace(/~1/g, '/').replace(/~0/g, '~')
}

function buildSchemaConstraints(schema: JsonObject): string[] | undefined {
  const constraints: string[] = []
  for (const key of CONSTRAINT_KEYS) {
    const value = schema[key]
    if (value !== undefined) {
      constraints.push(`${key}: ${JSON.stringify(value)}`)
    }
  }
  return constraints.length > 0 ? constraints : undefined
}

function buildSchemaNode(
  document: JsonObject,
  raw: unknown,
  ancestors: Set<string>,
): SchemaNode {
  if (raw === true) return {}
  if (raw === false) return { constraints: ['false schema (no value allowed)'] }
  const schema = expectObject(raw, 'schema')

  if (typeof schema.$ref === 'string') {
    const ref = schema.$ref
    const directName = directSchemaComponentName(ref)
    if (directName !== undefined) {
      const target = resolvePointer(document, ref)
      if (typeof target !== 'boolean' && !isObject(target)) {
        throw new Error(
          `Invalid OpenAPI 3.1 document: unresolved $ref "${ref}" does not target a schema`,
        )
      }
      const link: SchemaNode = { ref: directName }
      if (typeof schema.description === 'string') link.description = schema.description
      const constraints = buildSchemaConstraints(schema)
      if (constraints !== undefined) link.constraints = constraints
      return link
    }

    const refName = schemaRefName(ref)
    if (ancestors.has(ref)) {
      return { ref: refName, recursive: true }
    }
    const target = resolvePointer(document, ref)
    const nextAncestors = new Set(ancestors)
    nextAncestors.add(ref)
    const node = buildSchemaNode(document, target, nextAncestors)
    const withRef: SchemaNode = { ...node, ref: refName }
    if (typeof schema.description === 'string') {
      withRef.description = schema.description
    }
    return withRef
  }

  return buildSchemaBody(document, schema, ancestors)
}

function buildSchemaBody(
  document: JsonObject,
  schema: JsonObject,
  ancestors: Set<string>,
): SchemaNode {
  const node: SchemaNode = {}

  if (typeof schema.title === 'string') node.title = schema.title
  if (typeof schema.description === 'string') node.description = schema.description
  if (typeof schema.format === 'string') node.format = schema.format

  const types: string[] = []
  if (typeof schema.type === 'string') {
    types.push(schema.type)
  } else if (Array.isArray(schema.type)) {
    for (const value of schema.type) {
      if (typeof value === 'string') types.push(value)
    }
  }
  if (types.includes('null')) node.nullable = true
  const nonNullTypes = types.filter((value) => value !== 'null')
  if (nonNullTypes.length > 0) node.type = nonNullTypes.join(' | ')
  if (schema.nullable === true) node.nullable = true

  if (Array.isArray(schema.enum)) {
    const enumValues: Array<string | number | boolean | null> = []
    for (const value of schema.enum) {
      if (
        value === null ||
        typeof value === 'string' ||
        typeof value === 'number' ||
        typeof value === 'boolean'
      ) {
        enumValues.push(value)
      }
    }
    if (enumValues.length > 0) node.enumValues = enumValues
  }

  if ('const' in schema) {
    const constValue = schema.const
    if (
      constValue === null ||
      typeof constValue === 'string' ||
      typeof constValue === 'number' ||
      typeof constValue === 'boolean'
    ) {
      node.constValue = constValue
    }
  }

  if (isObject(schema.properties)) {
    const required = new Set<string>()
    if (Array.isArray(schema.required)) {
      for (const name of schema.required) {
        if (typeof name === 'string') required.add(name)
      }
    }
    const properties: SchemaProperty[] = []
    for (const [name, propertySchema] of Object.entries(schema.properties)) {
      properties.push({
        name,
        required: required.has(name),
        schema: buildSchemaNode(document, propertySchema, ancestors),
      })
    }
    if (properties.length > 0) node.properties = properties
  }

  if (typeof schema.additionalProperties === 'boolean') {
    node.additionalProperties = schema.additionalProperties
  } else if (isObject(schema.additionalProperties)) {
    node.additionalProperties = buildSchemaNode(document, schema.additionalProperties, ancestors)
  }

  if (isObject(schema.items) || typeof schema.items === 'boolean') {
    node.items = buildSchemaNode(document, schema.items, ancestors)
  }

  const variants: SchemaVariant[] = []
  for (const mode of ['oneOf', 'anyOf', 'allOf'] as const) {
    const list = schema[mode]
    if (!Array.isArray(list)) continue
    list.forEach((item, index) => {
      variants.push({
        mode,
        index,
        schema: buildSchemaNode(document, item, ancestors),
      })
    })
  }
  if (variants.length > 0) node.variants = variants

  const constraints = buildSchemaConstraints(schema)
  if (constraints !== undefined) node.constraints = constraints

  return node
}

function buildMediaSchemas(document: JsonObject, content: unknown): MediaSchema[] {
  if (content === undefined) return []
  const contentObject = expectObject(content, 'content')
  const media: MediaSchema[] = []
  for (const [mediaType, rawMedia] of Object.entries(contentObject)) {
    const mediaObject = expectObject(rawMedia, `media type "${mediaType}"`)
    const entry: MediaSchema = { mediaType }
    if (mediaObject.schema !== undefined) {
      entry.schema = buildSchemaNode(document, mediaObject.schema, new Set())
    }
    media.push(entry)
  }
  return media
}

function buildParameters(document: JsonObject, raw: unknown): ParameterView[] {
  if (raw === undefined) return []
  if (!Array.isArray(raw)) {
    throw new Error('Invalid OpenAPI 3.1 document: parameters must be an array')
  }
  const parameters: ParameterView[] = []
  for (const item of raw) {
    const parameter = expectObject(dereference(document, item), 'parameter')
    const name = expectString(parameter.name, 'parameter name')
    const location = expectString(parameter.in, `parameter "${name}" location`)
    const view: ParameterView = {
      name,
      location,
      required: parameter.required === true,
    }
    if (typeof parameter.description === 'string') view.description = parameter.description
    if (parameter.schema !== undefined) {
      view.schema = buildSchemaNode(document, parameter.schema, new Set())
    }
    if (parameter.content !== undefined) {
      view.content = buildMediaSchemas(document, parameter.content)
    }
    parameters.push(view)
  }
  return parameters
}

function mergeParameters(
  pathParameters: ParameterView[],
  operationParameters: ParameterView[],
): ParameterView[] {
  const merged = new Map<string, ParameterView>()
  for (const parameter of [...pathParameters, ...operationParameters]) {
    merged.set(`${parameter.location}:${parameter.name}`, parameter)
  }
  return [...merged.values()]
}

function buildRequestBody(document: JsonObject, raw: unknown): RequestBodyView | undefined {
  if (raw === undefined) return undefined
  const body = expectObject(dereference(document, raw), 'request body')
  const view: RequestBodyView = {
    required: body.required === true,
    content: buildMediaSchemas(document, body.content),
  }
  if (typeof body.description === 'string') view.description = body.description
  return view
}

function buildResponses(document: JsonObject, raw: unknown): ResponseView[] {
  const responses = expectObject(raw, 'responses')
  const statuses = Object.keys(responses)
  if (statuses.length === 0) {
    throw new Error('Invalid OpenAPI 3.1 document: responses must not be empty')
  }
  const result: ResponseView[] = []
  for (const status of statuses) {
    const response = expectObject(dereference(document, responses[status]), `response "${status}"`)
    const description = expectString(response.description, `response "${status}" description`)
    const headers: HeaderView[] = []
    if (response.headers !== undefined) {
      const headerObject = expectObject(response.headers, `response "${status}" headers`)
      for (const [name, rawHeader] of Object.entries(headerObject)) {
        const header = expectObject(dereference(document, rawHeader), `response header "${name}"`)
        const headerView: HeaderView = { name }
        if (typeof header.description === 'string') headerView.description = header.description
        if (header.required === true) headerView.required = true
        if (header.schema !== undefined) {
          headerView.schema = buildSchemaNode(document, header.schema, new Set())
        }
        headers.push(headerView)
      }
    }
    const view: ResponseView = {
      status,
      description,
      isError: /^[45]/.test(status),
      headers,
      content: buildMediaSchemas(document, response.content),
    }
    result.push(view)
  }
  return result
}

function buildSecurity(document: JsonObject, operation: JsonObject): SecurityRequirementView[] {
  const rawSecurity = Array.isArray(operation.security)
    ? operation.security
    : Array.isArray(document.security)
      ? document.security
      : []
  const requirements: SecurityRequirementView[] = []
  for (const requirement of rawSecurity) {
    const requirementObject = expectObject(requirement, 'security requirement')
    for (const [name, rawScopes] of Object.entries(requirementObject)) {
      if (!Array.isArray(rawScopes)) {
        throw new Error(
          `Invalid OpenAPI 3.1 document: security requirement "${name}" scopes must be an array`,
        )
      }
      requirements.push({
        name,
        scopes: rawScopes.filter((scope): scope is string => typeof scope === 'string'),
      })
    }
  }
  return requirements
}

function buildOperation(
  document: JsonObject,
  pathKey: string,
  methodKey: string,
  rawOperation: unknown,
  pathParameters: ParameterView[],
): OperationView {
  const label = `${methodKey.toUpperCase()} ${pathKey}`
  const operation = expectObject(rawOperation, `operation ${label}`)
  const operationId = expectString(operation.operationId, `operationId for ${label}`)
  const availabilityValue = operation['x-availability']
  if (availabilityValue !== 'live' && availabilityValue !== 'contract-only') {
    throw new Error(
      `Invalid OpenAPI 3.1 document: operation "${operationId}" must declare x-availability as "live" or "contract-only"`,
    )
  }
  const availability: Availability = availabilityValue
  const requestBody = buildRequestBody(document, operation.requestBody)
  const view: OperationView = {
    operationId,
    method: methodKey.toUpperCase(),
    path: pathKey,
    availability,
    tags: Array.isArray(operation.tags)
      ? operation.tags.filter((tag): tag is string => typeof tag === 'string')
      : [],
    security: buildSecurity(document, operation),
    parameters: mergeParameters(
      pathParameters,
      buildParameters(document, operation.parameters),
    ),
    responses: buildResponses(document, operation.responses),
  }
  if (typeof operation.summary === 'string') view.summary = operation.summary
  if (typeof operation.description === 'string') view.description = operation.description
  if (requestBody !== undefined) view.requestBody = requestBody
  return view
}

function buildSecuritySchemes(components: JsonObject | undefined): SecuritySchemeView[] {
  if (!components || components.securitySchemes === undefined) return []
  const schemeMap = expectObject(components.securitySchemes, 'components.securitySchemes')
  const schemes: SecuritySchemeView[] = []
  for (const name of Object.keys(schemeMap).sort((a, b) => a.localeCompare(b))) {
    const scheme = expectObject(schemeMap[name], `security scheme "${name}"`)
    const view: SecuritySchemeView = { name }
    if (typeof scheme.type === 'string') view.type = scheme.type
    if (typeof scheme.scheme === 'string') view.scheme = scheme.scheme
    if (typeof scheme.bearerFormat === 'string') view.bearerFormat = scheme.bearerFormat
    if (typeof scheme.description === 'string') view.description = scheme.description
    schemes.push(view)
  }
  return schemes
}

export function buildReferenceModel(openapiJson: string): ApiReferenceModel {
  if (openapiJson.trim().length === 0) {
    throw new Error('OpenAPI export failed: export-openapi produced no stdout')
  }

  let parsed: unknown
  try {
    parsed = JSON.parse(openapiJson)
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error)
    throw new Error(`OpenAPI export failed: stdout is not valid JSON (${message})`)
  }

  const document = expectObject(parsed, 'root')
  const openapiVersion = expectString(document.openapi, 'openapi version')
  if (!/^3\.1(?:\.\d+)?$/.test(openapiVersion)) {
    throw new Error(
      `Invalid OpenAPI 3.1 document: openapi version "${openapiVersion}" is not 3.1.x`,
    )
  }

  const info = expectObject(document.info, 'info')
  const infoView: ApiReferenceModel['info'] = {
    title: expectString(info.title, 'info.title'),
    version: expectString(info.version, 'info.version'),
  }
  if (typeof info.description === 'string') infoView.description = info.description

  const paths = expectObject(document.paths, 'paths')
  const pathEntries = Object.entries(paths)
  if (pathEntries.length === 0) {
    throw new Error('Invalid OpenAPI 3.1 document: paths must not be empty')
  }

  const liveOperations: OperationView[] = []
  const contractOnlyOperations: OperationView[] = []
  const seenOperationIds = new Set<string>()

  for (const [pathKey, rawPathItem] of pathEntries) {
    const pathItem = expectObject(rawPathItem, `path item "${pathKey}"`)
    const pathParameters = buildParameters(document, pathItem.parameters)
    for (const [methodKey, rawOperation] of Object.entries(pathItem)) {
      if (!Object.hasOwn(HTTP_METHODS, methodKey)) continue
      const operation = buildOperation(document, pathKey, methodKey, rawOperation, pathParameters)
      if (seenOperationIds.has(operation.operationId)) {
        throw new Error(
          `Invalid OpenAPI 3.1 document: duplicate operationId "${operation.operationId}"`,
        )
      }
      seenOperationIds.add(operation.operationId)
      if (operation.availability === 'live') {
        liveOperations.push(operation)
      } else {
        contractOnlyOperations.push(operation)
      }
    }
  }

  if (liveOperations.length !== 2) {
    throw new Error(
      `Invalid OpenAPI 3.1 document: expected exactly 2 live operations, found ${liveOperations.length}`,
    )
  }
  if (contractOnlyOperations.length !== 6) {
    throw new Error(
      `Invalid OpenAPI 3.1 document: expected exactly 6 contract-only operations, found ${contractOnlyOperations.length}`,
    )
  }

  const operationsById = new Map<string, OperationView>()
  for (const operation of [...liveOperations, ...contractOnlyOperations]) {
    operationsById.set(operation.operationId, operation)
  }
  for (const [operationId, method, path, availability] of EXPECTED_OPERATIONS) {
    const operation = operationsById.get(operationId)
    if (!operation) {
      throw new Error(
        `Invalid OpenAPI 3.1 document: missing operation "${operationId}" (${method} ${path})`,
      )
    }
    if (
      operation.method !== method ||
      operation.path !== path ||
      operation.availability !== availability
    ) {
      throw new Error(
        `Invalid OpenAPI 3.1 document: operation "${operationId}" must be ${method} ${path} with x-availability "${availability}"`,
      )
    }
  }
  if (operationsById.size !== EXPECTED_OPERATIONS.length) {
    throw new Error('Invalid OpenAPI 3.1 document: unexpected extra operations declared')
  }

  let components: JsonObject | undefined
  if (document.components !== undefined) {
    components = expectObject(document.components, 'components')
  }

  const schemas: SchemaDefinitionView[] = []
  if (components && components.schemas !== undefined) {
    const schemaMap = expectObject(components.schemas, 'components.schemas')
    for (const name of Object.keys(schemaMap).sort((a, b) => a.localeCompare(b))) {
      const escapedName = name.replace(/~/g, '~0').replace(/\//g, '~1')
      schemas.push({
        name,
        schema: buildSchemaNode(
          document,
          schemaMap[name],
          new Set([`#/components/schemas/${escapedName}`]),
        ),
      })
    }
  }

  return {
    info: infoView,
    openapiVersion,
    liveOperations,
    contractOnlyOperations,
    schemas,
    securitySchemes: buildSecuritySchemes(components),
  }
}
