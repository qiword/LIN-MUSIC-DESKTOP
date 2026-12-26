import { ref, shallowReactive } from '@common/utils/vueTools'


export const searchText = ref('')

export type onlineSource = LX.OnlineSource

// 当前搜索源（kw/tx/kg/.../all），供工具栏搜索框下拉与 Search 页共用
export const searchSource = ref<LX.OnlineSource | 'all'>('all')


export const historyList = shallowReactive<string[]>([])
