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
    'export-openapi stdout produces the current scaffold reference model',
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
          'createRun POST /api/v1/runs',
          'getRun GET /api/v1/runs/{run_id}',
          'getRunCoverage GET /api/v1/runs/{run_id}/coverage',
          'listRunPairs GET /api/v1/runs/{run_id}/pairs',
          'getRunPair GET /api/v1/runs/{run_id}/pairs/{pair_id}',
          'createPairReview POST /api/v1/runs/{run_id}/pairs/{pair_id}/reviews',
        ],
      )
      for (const operation of model.operations) {
        assert.equal(Object.hasOwn(operation, 'availability'), false)
      }
    },
  )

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
      const pathItem = document.paths['/api/v1/health']
      pathItem.post = pathItem.get
      delete pathItem.get
    }, /operation "getHealth" must be GET \/api\/v1\/health/)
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
