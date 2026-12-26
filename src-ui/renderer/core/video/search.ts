// 视频搜索关键字：顶部工具栏搜索框在视频页提交时写入，视频页监听后触发搜索。
import { ref } from '@common/utils/vueTools'

/** 工具栏搜索框最近一次在视频页提交的关键字（视频页初始化时也读它）。 */
export const videoSearchText = ref('')
/** 搜索请求序号：每次提交自增，保证重复搜同一关键字也能触发视频页跳转/重搜。 */
export const videoSearchSeq = ref(0)

/** 提交一次视频搜索：写入关键字（非空时）并递增请求序号。 */
export const requestVideoSearch = (text: string) => {
  const keyword = text.trim()
  if (keyword) videoSearchText.value = keyword
  videoSearchSeq.value++
}

/** 视频页搜索源：默认 B 站（视频搜索）；也可手动切成音乐源（提交后走 /search）。 */
export const VIDEO_SEARCH_SOURCE = 'bilibili'
export const VIDEO_SEARCH_LABEL = 'B站'
export const videoSearchSource = ref<string>(VIDEO_SEARCH_SOURCE)
