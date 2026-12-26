<template>
  <div :class="$style.container">
    <div :class="$style.header">
      <ul :class="$style.tabs">
        <li
          v-for="item in tabs"
          :key="item.id"
          :class="[$style.tab, { [$style.tabActive]: state.tab == item.id }]"
          role="tab"
          :aria-selected="state.tab == item.id"
          ignore-tip
          @click="handleTabChange(item.id)"
        >
          <span>{{ item.label }}</span>
        </li>
      </ul>
    </div>
    <div ref="contentEl" :class="$style.content" class="scroll" @scroll.passive="handleScroll">
      <div v-if="state.error" :class="$style.tip">{{ state.error }}</div>
      <div v-else-if="!state.list.length && !state.loading" :class="$style.tip">{{ t('video__no_item') }}</div>
      <div v-else :class="$style.grid">
        <div
          v-for="item in state.list"
          :key="item.id"
          :class="$style.card"
          :title="t('video__play')"
          role="button"
          @click="handlePlay(item)"
        >
          <div :class="$style.cover">
            <img
              v-if="item.cover"
              :class="$style.coverImg"
              loading="lazy"
              decoding="async"
              :src="item.cover"
              :alt="item.title"
            >
            <span :class="$style.duration">{{ formatDuration(item.duration) }}</span>
          </div>
          <div :class="$style.name">{{ item.title }}</div>
          <div :class="$style.meta">
            <span :class="$style.author">{{ item.author }}</span>
            <span :class="$style.play">▶ {{ formatPlayCount(item.play) }}</span>
          </div>
        </div>
      </div>
      <div v-if="state.loading" :class="$style.tip">{{ t('video__loading') }}</div>
      <div v-else-if="state.hasMore && state.list.length" :class="$style.more" role="button" @click="handleLoadMore">
        {{ t('video__load_more') }}
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from '@common/utils/vueTools'
import { useRouter } from '@common/utils/vueRouter'
import { useI18n } from '@renderer/plugins/i18n'
import { getRecommendVideos, getMusicZoneVideos, searchVideos } from '@renderer/core/video/bilibili'
import type { VideoItem, VideoListResult } from '@renderer/core/video/bilibili'
import { loadVideoFavorites, videoFavorites } from '@renderer/core/video/favorites'
import { videoSearchSeq, videoSearchText } from '@renderer/core/video/search'
import { videoListState, type VideoTabId } from '@renderer/core/video/state'

const t = useI18n()
const router = useRouter()
const state = videoListState
const contentEl = ref<HTMLElement | null>(null)

const tabs = computed(() => [
  { id: 'recommend' as VideoTabId, label: t('video__tab_recommend') },
  { id: 'music' as VideoTabId, label: t('video__tab_music') },
  { id: 'search' as VideoTabId, label: t('video__tab_search') },
  { id: 'favorite' as VideoTabId, label: t('video__tab_favorite') },
])

const getFavoriteVideos = async(): Promise<VideoListResult> => {
  await loadVideoFavorites()
  const list: VideoItem[] = videoFavorites.value.map(item => ({
    id: item.bvid,
    title: item.title,
    author: item.author,
    cover: item.cover,
    duration: item.duration,
    play: 0,
    url: `https://www.bilibili.com/video/${item.bvid}`,
  }))
  return { list, page: 1, hasMore: false }
}

const fetchPage = async(type: VideoTabId, pageNumber: number): Promise<VideoListResult> => {
  if (type === 'recommend') return getRecommendVideos(pageNumber)
  if (type === 'music') return getMusicZoneVideos()
  if (type === 'favorite') return getFavoriteVideos()
  return searchVideos(state.searchKeyword, pageNumber)
}

const load = async(pageNumber: number, append: boolean) => {
  const token = ++state.requestToken
  state.loading = true
  state.error = ''
  if (!append) {
    state.list = []
    state.hasMore = false
  }
  try {
    const result = await fetchPage(state.tab, pageNumber)
    if (token !== state.requestToken) return
    state.list = append ? [...state.list, ...result.list] : result.list
    state.page = result.page
    state.hasMore = result.hasMore
    state.loaded = true
  } catch (err) {
    if (token !== state.requestToken) return
    state.error = err instanceof Error ? err.message : String(err)
    state.loaded = true
  } finally {
    if (token === state.requestToken) state.loading = false
  }
}

const reload = () => {
  state.scrollTop = 0
  // 还没输入关键字时「搜索」页保持空态，不请求
  if (state.tab === 'search' && !state.searchKeyword) {
    state.requestToken++
    state.list = []
    state.hasMore = false
    state.error = ''
    state.loading = false
    state.loaded = true
    return
  }
  void load(1, false)
}

watch(() => state.tab, () => {
  reload()
})

// 收藏列表变化时刷新「收藏」页签。
watch(() => videoFavorites.value.length, () => {
  if (state.tab === 'favorite') reload()
})

// 顶部工具栏共用搜索框每次提交都用序号触发（即使关键字与上次相同），这里切到搜索页签并重搜。
const applySearchRequest = () => {
  state.searchKeyword = videoSearchText.value
  state.searchSeq = videoSearchSeq.value
  if (state.tab !== 'search') {
    state.tab = 'search'
  } else {
    reload()
  }
}
watch(videoSearchSeq, () => {
  applySearchRequest()
})

const restoreScroll = () => {
  const top = state.scrollTop
  if (!(top > 0)) return
  void nextTick().then(() => {
    const el = contentEl.value
    if (el != null) el.scrollTop = top
  })
}

onMounted(() => {
  // 在播放页/音乐搜索页提交了新的搜索请求（含重复同一关键字）后跳回列表：按请求关键字重搜。
  if (state.searchSeq !== videoSearchSeq.value) {
    applySearchRequest()
    return
  }
  // 首次进入才拉列表；从播放页返回时沿用上次的页签/搜索/列表/滚动位置。
  if (!state.loaded) reload()
  else restoreScroll()
})

const handleScroll = () => {
  const el = contentEl.value
  if (el != null) state.scrollTop = el.scrollTop
}

onBeforeUnmount(() => {
  const el = contentEl.value
  if (el != null) state.scrollTop = el.scrollTop
})

const handleTabChange = (id: VideoTabId) => {
  if (state.tab === id) return
  state.tab = id
}

const handleLoadMore = () => {
  if (state.loading || !state.hasMore) return
  void load(state.page + 1, true)
}

const handlePlay = (item: VideoItem) => {
  void router.push({
    path: '/video/play',
    query: {
      bvid: item.id,
      title: item.title,
      author: item.author,
      duration: String(Math.round(item.duration)),
      cover: item.cover,
    },
  })
}

const pad2 = (value: number): string => value < 10 ? `0${value}` : String(value)
const formatDuration = (seconds: number): string => {
  const total = Math.max(0, Math.floor(seconds))
  const s = total % 60
  const m = Math.floor(total / 60) % 60
  const h = Math.floor(total / 3600)
  return h > 0 ? `${h}:${pad2(m)}:${pad2(s)}` : `${m}:${pad2(s)}`
}
const formatPlayCount = (count: number): string => {
  if (count >= 100000000) return `${(count / 100000000).toFixed(1)}亿`
  if (count >= 10000) return `${(count / 10000).toFixed(1)}万`
  return String(count)
}
</script>

<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.container {
  display: flex;
  flex-flow: column nowrap;
  height: 100%;
}

.header {
  flex: none;
  display: flex;
  flex-flow: column nowrap;
  padding: 24px 24px 0 32px;
}

.tabs {
  display: flex;
  flex-flow: row nowrap;
  align-items: flex-end;
  gap: 44px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.tab {
  position: relative;
  font-size: 18px;
  font-weight: 500;
  line-height: 26px;
  padding: 0 0 12px 0;
  color: var(--color-search-row-font);
  cursor: pointer;
  transition: color .2s ease;

  &:hover {
    color: var(--color-primary);
  }
}

.tabActive {
  color: var(--color-primary);
  font-weight: 600;

  &::after {
    .mixin-after();
    left: 0;
    bottom: 0;
    width: 100%;
    height: 3px;
    border-radius: 2px;
    background-color: var(--color-primary);
  }
}

.content {
  flex: auto;
  min-height: 0;
  padding: 20px 32px 24px 32px;
}

.grid {
  display: flex;
  flex-flow: row wrap;
  align-content: flex-start;
  // 列间距用卡片 padding + 容器负 margin 实现（运行时 flex-basis 的 calc 会丢 px 项，
  // 而 gap 会把百分比 1/3 顶出容器）；始终 3 列。
  margin: 0 -10px;
}

.card {
  flex: 0 0 33.333%;
  box-sizing: border-box;
  min-width: 0;
  padding: 0 10px;
  margin-bottom: 24px;
  cursor: pointer;
}

.cover {
  position: relative;
  width: 100%;
  aspect-ratio: 16 / 9;
  border-radius: 8px;
  overflow: hidden;
  background-color: var(--color-primary-background);
}

.coverImg {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.duration {
  position: absolute;
  right: 6px;
  bottom: 6px;
  padding: 1px 5px;
  border-radius: 4px;
  font-size: 12px;
  line-height: 16px;
  color: #fff;
  background-color: rgba(0, 0, 0, .6);
}

.name {
  margin: 8px 0 4px 0;
  font-size: 14px;
  line-height: 20px;
  color: var(--color-search-row-font);
  .mixin-ellipsis-2();
}

.card:hover .name {
  color: var(--color-primary);
}

.meta {
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  gap: 8px;
  font-size: 12px;
  line-height: 18px;
  color: var(--color-search-muted);
}

.author {
  flex: 1 1 0;
  min-width: 0;
  .mixin-ellipsis-1();
}

.play {
  flex: none;
}

.tip {
  padding: 40px 0;
  text-align: center;
  font-size: 14px;
  color: var(--color-search-muted);
}

.more {
  width: 140px;
  height: 34px;
  line-height: 34px;
  margin: 20px auto 0 auto;
  text-align: center;
  font-size: 14px;
  border-radius: 17px;
  color: var(--color-search-row-font);
  background-color: var(--color-primary-background);
  cursor: pointer;
  transition: background-color .2s ease;

  &:hover {
    background-color: var(--color-primary-background-hover);
  }
}
</style>
