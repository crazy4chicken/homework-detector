import { spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import path from 'node:path'
import { openApiExportArgs, validateOpenApiExportResult } from './openapi-export.ts'
import type { OpenApiExportResult } from './openapi-export.ts'

export interface OpenApiLoaderSpawnOptions {
  cwd: string
  encoding: 'utf8'
  maxBuffer: number
  stdio: ['ignore', 'pipe', 'pipe']
  env: Record<string, string | undefined>
  timeout: number
}

export type OpenApiExportRunner = (
  command: string,
  args: string[],
  options: OpenApiLoaderSpawnOptions,
) => OpenApiExportResult

export interface OpenApiLoaderOptions {
  cwd?: string
  exists?: (candidate: string) => boolean
  run?: OpenApiExportRunner
  timeoutMs?: number
}

const DEFAULT_TIMEOUT_MS = 120_000

export function readOpenApiStdout(options: OpenApiLoaderOptions = {}): string {
  const cwd = options.cwd ?? process.cwd()
  const exists = options.exists ?? existsSync
  const run: OpenApiExportRunner =
    options.run ??
    ((command, args, spawnOptions) =>
      spawnSync(command, args, spawnOptions) as OpenApiExportResult)

  const candidates = [
    path.resolve(cwd, '../server/Cargo.toml'),
    path.resolve(cwd, 'server/Cargo.toml'),
    path.resolve(cwd, '../../server/Cargo.toml'),
  ]
  const manifestPath = candidates.find((candidate) => exists(candidate))
  if (!manifestPath) {
    throw new Error(
      `OpenAPI export failed: cannot locate server/Cargo.toml from docs build working directory "${cwd}"`,
    )
  }

  const result = run('cargo', openApiExportArgs(manifestPath), {
    cwd: path.dirname(path.dirname(manifestPath)),
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, CARGO_TERM_COLOR: 'never' },
    timeout: options.timeoutMs ?? DEFAULT_TIMEOUT_MS,
  })

  return validateOpenApiExportResult(result)
}
