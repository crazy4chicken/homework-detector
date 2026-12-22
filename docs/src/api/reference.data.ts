import { defineLoader } from 'vitepress'
import { readOpenApiStdout } from './openapi-loader'
import { buildReferenceModel } from './openapi-to-reference'
import type { ApiReferenceModel } from './reference-types'

declare const data: ApiReferenceModel
export { data }

export default defineLoader({
  async load(): Promise<ApiReferenceModel> {
    return buildReferenceModel(readOpenApiStdout())
  },
})
