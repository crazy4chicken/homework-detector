import { spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import path from 'node:path'
import { defineLoader } from 'vitepress'
import { buildReferenceModel } from './openapi-to-reference'
import type { ApiReferenceModel } from './reference-types'

function readOpenApiStdout(): string {
  const cwd = process.cwd()
  const candidates = [
    path.resolve(cwd, '../server/Cargo.toml'),
    path.resolve(cwd, 'server/Cargo.toml'),
    path.resolve(cwd, '../../server/Cargo.toml'),
  ]
  const manifestPath = candidates.find((candidate) => existsSync(candidate))
  if (!manifestPath) {
    throw new Error(
      `OpenAPI export failed: cannot locate server/Cargo.toml from docs build working directory "${cwd}"`,
    )
  }

  const result = spawnSync(
    'cargo',
    ['run', '--locked', '--quiet', '--manifest-path', manifestPath, '--bin', 'export-openapi'],
    {
      cwd: path.dirname(path.dirname(manifestPath)),
      encoding: 'utf8',
      maxBuffer: 64 * 1024 * 1024,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, CARGO_TERM_COLOR: 'never' },
    },
  )

  if (result.error) {
    throw new Error(`OpenAPI export failed: could not run cargo (${result.error.message})`)
  }
  if (result.status !== 0) {
    const stderr = (result.stderr ?? '').trim()
    const detail = stderr.length > 0 ? `\n${stderr}` : ''
    const status = result.status === null ? `signal ${result.signal ?? 'unknown'}` : `status ${result.status}`
    throw new Error(
      `OpenAPI export failed: cargo run --locked --quiet --manifest-path ../server/Cargo.toml --bin export-openapi exited with ${status}${detail}`,
    )
  }

  const stdout = result.stdout ?? ''
  if (stdout.trim().length === 0) {
    throw new Error('OpenAPI export failed: export-openapi wrote no stdout')
  }
  return stdout
}

declare const data: ApiReferenceModel
export { data }

export default defineLoader({
  async load(): Promise<ApiReferenceModel> {
    return buildReferenceModel(readOpenApiStdout())
  },
})
