const { base, typescript } = require('./.eslintrc.base.cjs')

module.exports = {
  root: true,
  ...base,
  overrides: [
    {
      ...typescript,
      parserOptions: {
        project: './tsconfig.json',
      },
    },
    {
      files: ['src-ui/renderer/core/domain/**/*.ts'],
      rules: {
        'no-restricted-imports': ['error', {
          paths: [
            { name: '@renderer/core/capability', message: '' },
            { name: '@renderer/core/adapter', message: '' },
            { name: '@renderer/store', message: '' },
            { name: '@renderer/utils', message: '' },
          ],
          patterns: [
            { group: ['@renderer/core/capability/*', '@renderer/core/adapter/*', '@renderer/store/*', '@renderer/utils/*', '@renderer/views/*', '@renderer/components/*'], message: 'core/domain 是纯领域层，不能反向依赖上层模块' },
          ],
        }],
      },
    },
    {
      files: ['src-ui/renderer/core/capability/**/*.ts'],
      rules: {
        'no-restricted-imports': ['error', {
          patterns: [
            { group: ['@renderer/views/*', '@renderer/components/*', '@renderer/store/*'], message: 'core/capability 是能力门面，不能依赖视图/组件/store' },
          ],
        }],
      },
    },
  ],
  ignorePatterns: [
    'node_modules',
    '*.min.js',
    'dist',
    'build',
  ],
}
