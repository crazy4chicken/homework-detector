import { defineConfig } from 'vitepress'

const themeLabelPatches: Record<string, Array<[string, string]>> = {
  'VPNavBarMenu.vue': [['Main Navigation', '主导航']],
  'VPSidebar.vue': [['Sidebar Navigation', '侧边栏导航']],
  'VPDocFooter.vue': [['>Pager</span>', '>页面导航</span>']],
  'VPNavBarExtra.vue': [['label="extra navigation"', 'label="更多导航"']],
  'VPNavBarHamburger.vue': [['aria-label="mobile navigation"', 'aria-label="移动端导航"']],
  'VPSidebarItem.vue': [['aria-label="toggle section"', 'aria-label="展开或收起分组"']],
}

const themeLabelPlugin = {
  name: 'docs-theme-label-zh',
  enforce: 'pre' as const,
  transform(code: string, id: string) {
    const file = id.split('?', 1)[0].replace(/\\/g, '/')
    if (!file.includes('/vitepress/dist/client/theme-default/') || !file.endsWith('.vue')) {
      return null
    }
    const patches = themeLabelPatches[file.slice(file.lastIndexOf('/') + 1)]
    if (!patches) return null
    let next = code
    for (const [from, to] of patches) {
      next = next.replaceAll(from, to)
    }
    return next === code ? null : next
  },
}

export default defineConfig({
  lang: 'zh-CN',
  title: '作业相似度审查文档',
  description: '面向授权审查者的文档：基于证据审查文本与代码作业的抄袭风险。',
  srcDir: 'src',
  srcExclude: [
    '**/*.spec.md',
    '**/*.task.md',
    '**/AGENTS.md',
    '**/architecture.spec.md',
    '**/architecture.task.md',
    '**/.gitignore',
    '**/.omp/**',
    '**/.orca/**',
  ],
  markdown: {
    codeCopyButtonTitle: '复制代码',
  },
  transformHead(ctx) {
    if (ctx.page !== '404.md') return
    return [['meta', { name: 'description', content: '页面未找到' }]]
  },
  vite: {
    plugins: [themeLabelPlugin],
  },
  themeConfig: {
    nav: [
      { text: '首页', link: '/' },
      { text: '概览', link: '/guide/overview' },
      { text: '公开 API 参考', link: '/api/' },
    ],
    sidebar: [
      {
        text: '指南',
        items: [
          { text: '概览', link: '/guide/overview' },
          { text: '核心概念', link: '/guide/overview#core-concepts' },
          { text: '技术概览', link: '/guide/technical-overview' },
          { text: '真实数据与模型训练', link: '/guide/data-and-training' },
          { text: '责任使用与限制', link: '/guide/responsible-use' },
        ],
      },
      {
        text: '参考',
        items: [{ text: '公开 API 参考', link: '/api/' }],
      },
    ],
    outline: {
      label: '本页目录',
    },
    docFooter: {
      prev: '上一页',
      next: '下一页',
    },
    returnToTopLabel: '返回顶部',
    sidebarMenuLabel: '菜单',
    darkModeSwitchLabel: '外观',
    lightModeSwitchTitle: '切换到浅色模式',
    darkModeSwitchTitle: '切换到深色模式',
    langMenuLabel: '切换语言',
    skipToContentLabel: '跳到主要内容',
    notFound: {
      title: '页面未找到',
      quote: '你访问的页面不存在或已被移动。',
      linkLabel: '返回首页',
      linkText: '返回首页',
    },
    footer: {
      message: '用于授权人工审查的证据支持。相似度不能证明抄袭。',
      copyright: '作业相似度审查文档',
    },
  },
})
