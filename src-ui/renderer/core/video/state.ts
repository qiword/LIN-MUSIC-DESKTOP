// 视频列表页的跨路由持久状态：返回列表时恢复页签/搜索/列表/滚动位置，
// 不重新请求热门列表。
import { reactive } from '@common/utils/vueTools'
import type { VideoItem } from './bilibili'

export type VideoTabId = 'recommend' | 'music' | 'search' | 'favorite'

export interface VideoListState {
  tab: VideoTabId
  searchKeyword: string
  list: VideoItem[]
  page: number
  hasMore: boolean
  loading: boolean
  error: string
  /** 首次成功加载后置位，返回列表时据此免去重复请求。 */
  loaded: boolean
  /** 最近一次已应用的视频搜索请求序号（对齐 videoSearchSeq）。 */
  searchSeq: number
  scrollTop: number
  requestToken: number
}

export const videoListState = reactive<VideoListState>({
  tab: 'recommend',
  searchKeyword: '',
  list: [],
  page: 1,
  hasMore: false,
  loading: false,
  error: '',
  loaded: false,
  searchSeq: 0,
  scrollTop: 0,
  requestToken: 0,
})
