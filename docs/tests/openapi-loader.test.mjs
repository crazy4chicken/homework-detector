import assert from 'node:assert/strict'
import path from 'node:path'
import { before, describe, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { openApiExportArgs } from '../src/api/openapi-export.ts'
import { readOpenApiStdout } from '../src/api/openapi-loader.ts'
import { buildReferenceModel } from '../src/api/openapi-to-reference.ts'

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const docsDir = path.join(repoRoot, 'docs')
const serverDir = path.join(repoRoot, 'server')
const manifestPath = path.join(serverDir, 'Cargo.toml')
const CARGO_TIMEOUT_MS = 120_000

test('shared loader invokes cargo from the repo root with the real --manifest-path', () => {
  const stdout = '{"openapi":"3.1.0"}\n'
  let invocation
  const loaded = readOpenApiStdout({
    cwd: docsDir,
    timeoutMs: 5000,
    run(command, args, options) {
      invocation = { command, args, options }
      return { status: 0, signal: null, stderr: '', stdout }
    },
  })

  assert.equal(loaded, stdout)
  assert.equal(invocation.command, 'cargo')
  assert.deepEqual(invocation.args, openApiExportArgs(manifestPath))
  assert.equal(invocation.options.cwd, repoRoot)
  assert.equal(invocation.options.timeout, 5000)
})

test('shared loader invokes the exporter fresh on every call', () => {
  let calls = 0
  const run = () => {
    calls += 1
    return { status: 0, signal: null, stderr: '', stdout: `{"call":${calls}}\n` }
  }
  assert.equal(readOpenApiStdout({ cwd: docsDir, run }), '{"call":1}\n')
  assert.equal(readOpenApiStdout({ cwd: docsDir, run }), '{"call":2}\n')
  assert.equal(calls, 2)
})

test('shared loader rejects a missing server manifest without running cargo', () => {
  let ran = false
  assert.throws(
    () =>
      readOpenApiStdout({
        cwd: docsDir,
        exists: () => false,
        run() {
          ran = true
          return { status: 0, stdout: '{}' }
        },
      }),
    (error) =>
      error instanceof Error &&
      error.message.includes(
        `cannot locate server/Cargo.toml from docs build working directory "${docsDir}"`,
      ),
  )
  assert.equal(ran, false)
})

test('shared loader rejects exporter process start failure', () => {
  assert.throws(
    () =>
      readOpenApiStdout({
        cwd: docsDir,
        run: () => ({
          error: new Error('spawn cargo ENOENT'),
          status: null,
        }),
      }),
    /OpenAPI export failed: could not run cargo \(spawn cargo ENOENT\)/,
  )
})

test('shared loader rejects non-zero exporter exit with stderr detail', () => {
  assert.throws(
    () =>
      readOpenApiStdout({
        cwd: docsDir,
        run: () => ({
          status: 101,
          stderr: 'error: could not compile `homework-server`\n',
          stdout: '',
        }),
      }),
    /exited with status 101[\s\S]*could not compile/,
  )
})

test('shared loader reports a terminating signal when status is null', () => {
  assert.throws(
    () =>
      readOpenApiStdout({
        cwd: docsDir,
        run: () => ({
          status: null,
          signal: 'SIGKILL',
          stdout: '',
        }),
      }),
    /exited with signal SIGKILL/,
  )
})

test('shared loader rejects empty exporter stdout', () => {
  for (const stdout of ['', '   \n\t', undefined]) {
    assert.throws(
      () =>
        readOpenApiStdout({
          cwd: docsDir,
          run: () => ({ status: 0, stdout }),
        }),
      /export-openapi wrote no stdout/,
    )
  }
})

test('reference builder rejects malformed JSON and empty output', () => {
  assert.throws(() => buildReferenceModel('{"openapi":'), /stdout is not valid JSON/)
  assert.throws(
    () => buildReferenceModel(' \n'),
    /OpenAPI export failed: export-openapi produced no stdout/,
  )
})

describe('real server contract', () => {
  let baseJson
  let baseDocument

  before(() => {
    baseJson = readOpenApiStdout({ cwd: docsDir, timeoutMs: CARGO_TIMEOUT_MS })
    baseDocument = JSON.parse(baseJson)
  })

  function mutateBase(mutate) {
    const document = structuredClone(baseDocument)
    mutate(document)
    return JSON.stringify(document)
  }

  function expectInvalid(mutate, pattern) {
    assert.throws(() => buildReferenceModel(mutateBase(mutate)), pattern)
  }

  function getOperation(document, pathKey, methodKey = 'get') {
    const pathItem = document.paths[pathKey]
    assert.ok(pathItem && typeof pathItem === 'object', `missing path ${pathKey}`)
    const operation = pathItem[methodKey]
    assert.ok(
      operation && typeof operation === 'object',
      `missing ${methodKey.toUpperCase()} ${pathKey}`,
    )
    return operation
  }

  function findRefHolder(value) {
    if (Array.isArray(value)) {
      for (const item of value) {
        const found = findRefHolder(item)
        if (found) return found
      }
      return undefined
    }
    if (value && typeof value === 'object') {
      if (typeof value.$ref === 'string') return value
      for (const child of Object.values(value)) {
        const found = findRefHolder(child)
        if (found) return found
      }
    }
    return undefined
  }

  test(
    'fresh export-openapi stdout produces all eighteen operations in a status-neutral model',
    { timeout: CARGO_TIMEOUT_MS + 10_000 },
    () => {
      const model = buildReferenceModel(baseJson)
      assert.equal(model.openapiVersion, baseDocument.openapi)
      assert.deepEqual(
        model.operations.map(
          (operation) => `${operation.operationId} ${operation.method} ${operation.path}`,
        ),
        [
          'getHealth GET /api/v1/health',
          'getOpenApiDocument GET /api/v1/openapi.json',
          'login POST /api/v1/auth/login',
          'logout POST /api/v1/auth/logout',
          'getCurrentUser GET /api/v1/auth/me',
          'changePassword POST /api/v1/auth/password',
          'createUser POST /api/v1/users',
          'listUsers GET /api/v1/users',
          'getUser GET /api/v1/users/{user_id}',
          'updateUser PATCH /api/v1/users/{user_id}',
          'deleteUser DELETE /api/v1/users/{user_id}',
          'resetPassword POST /api/v1/users/{user_id}/reset-password',
          'createRun POST /api/v1/runs',
          'getRun GET /api/v1/runs/{run_id}',
          'getRunCoverage GET /api/v1/runs/{run_id}/coverage',
          'listRunPairs GET /api/v1/runs/{run_id}/pairs',
          'getRunPair GET /api/v1/runs/{run_id}/pairs/{pair_id}',
          'createPairReview POST /api/v1/runs/{run_id}/pairs/{pair_id}/reviews',
        ],
      )
      assert.deepEqual(
        [...new Set(model.operations.map((operation) => operation.method))].sort(),
        ['DELETE', 'GET', 'PATCH', 'POST'],
      )

      function assertNoAvailabilityFields(value, path) {
        if (Array.isArray(value)) {
          value.forEach((item, index) => assertNoAvailabilityFields(item, `${path}[${index}]`))
          return
        }
        if (!value || typeof value !== 'object') return
        for (const [key, child] of Object.entries(value)) {
          assert.equal(
            key === 'availability' || key === 'x-availability',
            false,
            `public model leaks availability field at ${path}.${key}`,
          )
          assertNoAvailabilityFields(child, `${path}.${key}`)
        }
      }
      assertNoAvailabilityFields(model, 'model')
    },
  )

  test('fresh exporter metadata marks twelve live and six contract-only operations', () => {
    const declared = []
    for (const [pathKey, pathItem] of Object.entries(baseDocument.paths)) {
      if (!pathItem || typeof pathItem !== 'object') continue
      for (const [methodKey, operation] of Object.entries(pathItem)) {
        if (!operation || typeof operation !== 'object') continue
        if (!('x-availability' in operation)) continue
        declared.push({
          operationId: operation.operationId,
          availability: operation['x-availability'],
          route: `${methodKey.toUpperCase()} ${pathKey}`,
        })
      }
    }

    assert.equal(declared.length, 18)
    assert.deepEqual(
      declared
        .filter((entry) => entry.availability === 'live')
        .map((entry) => entry.operationId)
        .sort(),
      [
        'changePassword',
        'createUser',
        'deleteUser',
        'getCurrentUser',
        'getHealth',
        'getOpenApiDocument',
        'getUser',
        'listUsers',
        'login',
        'logout',
        'resetPassword',
        'updateUser',
      ].sort(),
    )
    assert.deepEqual(
      declared
        .filter((entry) => entry.availability === 'contract-only')
        .map((entry) => entry.operationId)
        .sort(),
      [
        'createPairReview',
        'createRun',
        'getRun',
        'getRunCoverage',
        'getRunPair',
        'listRunPairs',
      ].sort(),
    )
  })

  test('parses 204 responses without bodies and response headers', () => {
    const model = buildReferenceModel(baseJson)
    const operations = new Map(
      model.operations.map((operation) => [operation.operationId, operation]),
    )

    for (const operationId of ['logout', 'changePassword', 'deleteUser', 'resetPassword']) {
      const operation = operations.get(operationId)
      assert.ok(operation, `missing operation ${operationId}`)
      const response = operation.responses.find((entry) => entry.status === '204')
      assert.ok(response, `${operationId} must declare 204`)
      assert.equal(response.isError, false)
      assert.ok(response.description)
      assert.deepEqual(response.content, [])
    }

    const createRun202 = operations
      .get('createRun')
      .responses.find((response) => response.status === '202')
    assert.ok(createRun202)
    const location = createRun202.headers.find((header) => header.name === 'Location')
    assert.ok(location)
    assert.equal(location.schema?.type, 'string')

    for (const operationId of [
      'createRun',
      'getRun',
      'getRunCoverage',
      'listRunPairs',
      'getRunPair',
      'createPairReview',
      'logout',
      'getCurrentUser',
      'changePassword',
      'createUser',
      'listUsers',
      'getUser',
      'updateUser',
      'deleteUser',
      'resetPassword',
    ]) {
      const operation = operations.get(operationId)
      const unauthorized = operation.responses.find((response) => response.status === '401')
      assert.ok(unauthorized, `${operationId} must declare 401`)
      const challenge = unauthorized.headers.find((header) => header.name === 'WWW-Authenticate')
      assert.ok(challenge, `${operationId} 401 must declare WWW-Authenticate`)
      assert.equal(challenge.schema?.type, 'string')
    }
  })

  test('builds the DTO schema tree with resolved links, arrays, alternatives, and labels', () => {
    const model = buildReferenceModel(baseJson)
    const schemaNames = new Set(model.schemas.map((definition) => definition.name))

    for (const required of [
      'ErrorResponse',
      'User',
      'LoginRequest',
      'LoginResponse',
      'ChangePasswordRequest',
      'UserCreateRequest',
      'UserUpdateRequest',
      'UserListResponse',
      'ResetPasswordRequest',
      'RunCreateRequest',
      'RunDetail',
      'CoverageLedger',
      'PairPage',
      'PairDetail',
      'PairReviewRequest',
      'PairReview',
    ]) {
      assert.equal(schemaNames.has(required), true, `missing schema definition ${required}`)
    }

    const stats = {
      properties: 0,
      requiredProperties: 0,
      descriptions: 0,
      nullable: 0,
      constraints: 0,
      items: 0,
      variants: 0,
      refs: 0,
    }
    const referencedNames = new Set()

    function visit(node) {
      assert.ok(node && typeof node === 'object')
      if (node.ref) {
        assert.equal(schemaNames.has(node.ref), true, `unresolved schema link ${node.ref}`)
        stats.refs += 1
        referencedNames.add(node.ref)
      }
      if (node.description) stats.descriptions += 1
      if (node.nullable) stats.nullable += 1
      if (node.constraints?.length) stats.constraints += 1
      for (const property of node.properties ?? []) {
        stats.properties += 1
        if (property.required) stats.requiredProperties += 1
        visit(property.schema)
      }
      if (node.items) {
        stats.items += 1
        visit(node.items)
      }
      if (node.additionalProperties && typeof node.additionalProperties === 'object') {
        visit(node.additionalProperties)
      }
      for (const variant of node.variants ?? []) {
        stats.variants += 1
        visit(variant.schema)
      }
    }

    for (const definition of model.schemas) visit(definition.schema)

    assert.ok(stats.properties > 0)
    assert.ok(stats.requiredProperties > 0)
    assert.ok(stats.descriptions > 0)
    assert.ok(stats.nullable > 0)
    assert.ok(stats.constraints > 0)
    assert.ok(stats.items > 0)
    assert.ok(stats.variants > 0)
    assert.ok(stats.refs > 0)
    assert.ok(referencedNames.size > 0)

    const riskAssessment = model.schemas.find((definition) => definition.name === 'RiskAssessment')
    assert.ok(riskAssessment)
    assert.ok((riskAssessment.schema.variants?.length ?? 0) >= 2)
  })

  test('exposes the optional closed ErrorDiagnostic schema', () => {
    const model = buildReferenceModel(baseJson)
    const errorDiagnostic = model.schemas.find(
      (definition) => definition.name === 'ErrorDiagnostic',
    )
    assert.ok(errorDiagnostic, 'missing schema definition ErrorDiagnostic')
    assert.equal(errorDiagnostic.schema.additionalProperties, false)
    const diagnosticProperties = new Map(
      (errorDiagnostic.schema.properties ?? []).map((property) => [property.name, property]),
    )
    assert.deepEqual(
      [...diagnosticProperties.keys()].sort(),
      ['cause', 'invariant', 'pair_id', 'retryable', 'run_id', 'stage'],
    )
    assert.deepEqual(
      [...diagnosticProperties.values()]
        .filter((property) => property.required)
        .map((property) => property.name)
        .sort(),
      ['cause', 'retryable', 'stage'],
    )
    assert.equal(diagnosticProperties.get('retryable').schema.type, 'boolean')

    const errorResponse = model.schemas.find(
      (definition) => definition.name === 'ErrorResponse',
    )
    assert.ok(errorResponse, 'missing schema definition ErrorResponse')
    const errorProperty = errorResponse.schema.properties?.find(
      (property) => property.name === 'error',
    )
    assert.ok(errorProperty, 'missing ErrorResponse.error property')
    const diagnosticProperty = errorProperty.schema.properties?.find(
      (property) => property.name === 'diagnostic',
    )
    assert.ok(diagnosticProperty, 'missing ErrorResponse.error.diagnostic property')
    assert.equal(diagnosticProperty.required, false)
    assert.equal(diagnosticProperty.schema.ref, 'ErrorDiagnostic')
  })

  test('rejects invalid OpenAPI 3.1 structure', () => {
    assert.throws(() => buildReferenceModel('[]'), /root must be an object/)
    assert.throws(() => buildReferenceModel('{}'), /openapi version must be a non-empty string/)
    expectInvalid((document) => {
      document.openapi = '3.0.3'
    }, /is not 3\.1\.x/)
    expectInvalid((document) => {
      delete document.info
    }, /info must be an object/)
    expectInvalid((document) => {
      document.paths = {}
    }, /paths must not be empty/)
    expectInvalid((document) => {
      getOperation(document, '/api/v1/health').responses = {}
    }, /responses must not be empty/)
  })

  test('rejects a response without the required description', () => {
    expectInvalid((document) => {
      const responses = getOperation(document, '/api/v1/health').responses
      assert.ok(responses && typeof responses === 'object', 'missing health responses')
      const response = responses['200']
      assert.ok(response && typeof response === 'object', 'missing health 200 response')
      delete response.description
    }, /response "200" description must be a non-empty string/)
  })

  test('rejects missing or invalid x-availability metadata', () => {
    expectInvalid((document) => {
      delete getOperation(document, '/api/v1/health')['x-availability']
    }, /operation "getHealth" must declare x-availability as "live" or "contract-only"/)
    for (const value of [null, '', 'beta', 1, true, ['live']]) {
      expectInvalid((document) => {
        getOperation(document, '/api/v1/health')['x-availability'] = value
      }, /operation "getHealth" must declare x-availability as "live" or "contract-only"/)
    }
  })

  test('produces an identical model for mixed, all-live, and all-contract-only metadata', () => {
    function withAvailability(value) {
      return mutateBase((document) => {
        for (const pathItem of Object.values(document.paths)) {
          for (const operation of Object.values(pathItem)) {
            if (operation && typeof operation === 'object' && 'x-availability' in operation) {
              operation['x-availability'] = value
            }
          }
        }
      })
    }

    const mixed = buildReferenceModel(baseJson)
    assert.deepEqual(buildReferenceModel(withAvailability('live')), mixed)
    assert.deepEqual(buildReferenceModel(withAvailability('contract-only')), mixed)

    const reordered = mutateBase((document) => {
      document.paths = Object.fromEntries(Object.entries(document.paths).reverse())
    })
    assert.deepEqual(buildReferenceModel(reordered), mixed)
  })

  test('rejects missing, extra, duplicate, or mismatched operations', () => {
    expectInvalid((document) => {
      getOperation(document, '/api/v1/health').operationId = 'renamedHealth'
    }, /missing operation "getHealth"/)
    expectInvalid((document) => {
      delete document.paths['/api/v1/runs'].post
    }, /missing operation "createRun"/)
    expectInvalid((document) => {
      delete document.paths['/api/v1/auth/login'].post
    }, /missing operation "login"/)
    expectInvalid((document) => {
      const pathItem = document.paths['/api/v1/health']
      pathItem.post = pathItem.get
      delete pathItem.get
    }, /operation "getHealth" must be GET \/api\/v1\/health/)
    expectInvalid((document) => {
      const pathItem = document.paths['/api/v1/users/{user_id}']
      pathItem.put = pathItem.patch
      delete pathItem.patch
    }, /operation "updateUser" must be PATCH \/api\/v1\/users\/\{user_id\}/)
    expectInvalid((document) => {
      document.paths['/api/v1/healthz'] = document.paths['/api/v1/health']
      delete document.paths['/api/v1/health']
    }, /operation "getHealth" must be GET \/api\/v1\/health/)
    expectInvalid((document) => {
      getOperation(document, '/api/v1/openapi.json').operationId = 'getHealth'
    }, /duplicate operationId "getHealth"/)
    expectInvalid((document) => {
      const extra = structuredClone(getOperation(document, '/api/v1/health'))
      extra.operationId = 'extraLive'
      document.paths['/api/v1/extra'] = { get: extra }
    }, /unexpected extra operations declared/)
  })

  test('rejects unresolved or unsupported schema references', () => {
    expectInvalid((document) => {
      const holder = findRefHolder(document.paths)
      assert.ok(holder, 'expected the real contract to contain a $ref under paths')
      holder.$ref = '#/components/schemas/DoesNotExist'
    }, /unresolved \$ref "#\/components\/schemas\/DoesNotExist"/)
    expectInvalid((document) => {
      const holder = findRefHolder(document.paths)
      assert.ok(holder, 'expected the real contract to contain a $ref under paths')
      holder.$ref = 'https://example.com/openapi.json#/components/schemas/External'
    }, /unsupported \$ref/)
  })
})
