// 视频收藏：持久化到状态存储（winMain_save_data / get_data 的 videoFavorites 键）。
import { ref } from '@common/utils/vueTools'
import { getVideoFavorites, saveVideoFavorites } from '@renderer/core/capability/list'

export interface VideoFavoriteItem {
  /** 视频 bvid */
  bvid: string
  /** 收藏时的分P cid（可选，用于从收藏定位分P）。 */
  cid?: number
  title: string
  author: string
  cover: string
  /** 分P/视频时长（秒） */
  duration: number
  addedAt: number
}

export const videoFavorites = ref<VideoFavoriteItem[]>([])

let loaded = false
let loadingPromise: Promise<void> | null = null

const normalizeItem = (raw: unknown): VideoFavoriteItem | null => {
  if (raw == null || typeof raw !== 'object') return null
  const item = raw as Record<string, unknown>
  const bvid = typeof item.bvid === 'string' ? item.bvid : ''
  if (!bvid) return null
  const cid = typeof item.cid === 'number' && Number.isFinite(item.cid) && item.cid > 0 ? item.cid : undefined
  const duration = typeof item.duration === 'number' && Number.isFinite(item.duration) && item.duration > 0 ? item.duration : 0
  const addedAt = typeof item.addedAt === 'number' && Number.isFinite(item.addedAt) ? item.addedAt : Date.now()
  return {
    bvid,
    cid,
    title: typeof item.title === 'string' ? item.title : bvid,
    author: typeof item.author === 'string' ? item.author : '',
    cover: typeof item.cover === 'string' ? item.cover : '',
    duration,
    addedAt,
  }
}

/** 首次读取收藏列表（幂等；失败时视为空列表，不阻塞 UI）。 */
export const loadVideoFavorites = async(): Promise<void> => {
  if (loaded) return
  if (loadingPromise != null) return loadingPromise
  loadingPromise = (async () => {
    try {
      const list = await getVideoFavorites()
      if (Array.isArray(list)) {
        videoFavorites.value = list
          .map(normalizeItem)
          .filter((item): item is VideoFavoriteItem => item != null)
      }
    } catch (err) {
      console.error('load video favorites failed:', err)
    } finally {
      loaded = true
      loadingPromise = null
    }
  })()
  return loadingPromise
}

const persist = () => {
  saveVideoFavorites(videoFavorites.value)
}

export const isVideoFavorite = (bvid: string): boolean => {
  if (!bvid) return false
  return videoFavorites.value.some(item => item.bvid === bvid)
}

export const addVideoFavorite = async(item: VideoFavoriteItem): Promise<void> => {
  await loadVideoFavorites()
  const index = videoFavorites.value.findIndex(fav => fav.bvid === item.bvid)
  if (index > -1) videoFavorites.value.splice(index, 1, item)
  else videoFavorites.value.unshift({ ...item, addedAt: item.addedAt || Date.now() })
  persist()
}

export const removeVideoFavorite = async(bvid: string): Promise<void> => {
  await loadVideoFavorites()
  const index = videoFavorites.value.findIndex(fav => fav.bvid === bvid)
  if (index < 0) return
  videoFavorites.value.splice(index, 1)
  persist()
}
