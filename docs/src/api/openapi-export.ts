export interface OpenApiExportResult {
  error?: Error
  status: number | null
  signal?: string | null
  stderr?: string | null
  stdout?: string | null
}

export function openApiExportArgs(manifestPath: string): string[] {
  return [
    'run',
    '--locked',
    '--quiet',
    '--manifest-path',
    manifestPath,
    '--bin',
    'export-openapi',
  ]
}

export function validateOpenApiExportResult(result: OpenApiExportResult): string {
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
