<template>
  <div :class="$style.container">
    <div :class="$style.header">
      <div :class="$style.info">
        <div :class="$style.name">{{ title }}</div>
        <div v-if="author" :class="$style.author">{{ author }}</div>
      </div>
    </div>
    <div :class="$style.body">
      <div v-if="pages.length > 1" :class="$style.navPanel">
        <div :class="$style.navHeader">
          <span :class="$style.navTitle">{{ t('video__pages_title') }}</span>
          <span :class="$style.navCount">{{ currentIndex + 1 }}/{{ pages.length }}</span>
        </div>
        <div :class="[$style.navList, 'scroll']">
          <div
            v-for="(page, index) in pages"
            :key="page.cid"
            :class="[$style.navItem, { [$style.navItemActive]: index === currentIndex }]"
            role="button"
            :aria-label="page.title"
            :title="page.title"
            @click="handleSelectPage(index)"
          >
            <span :class="$style.navItemTitle">{{ page.title }}</span>
            <span :class="$style.navItemDuration">{{ formatDuration(page.duration) }}</span>
          </div>
        </div>
      </div>
      <div :class="$style.stage">
        <!-- <video> 由 core/video/player 单例管理并挂入本容器：离开播放页只挪走不暂停。 -->
        <div ref="stageEl" :class="$style.videoHost" />
        <div v-if="error" :class="$style.tip">{{ error }}</div>
        <div v-else-if="!ready" :class="$style.tip">{{ t('video__loading') }}</div>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from '@common/utils/vueTools'
import { useRoute, useRouter } from '@common/utils/vueRouter'
import { useI18n } from '@renderer/plugins/i18n'
import { pause as pauseMusic } from '@renderer/core/player'
import { getPlayInfo } from '@renderer/core/video/bilibili'
import {
  getCurrentVideoCid,
  mountVideoStage,
  openVideo,
  parkVideo,
  selectVideoPage,
  videoIsOpenFor,
  videoPagesState,
} from '@renderer/core/video/player'

const t = useI18n()
const route = useRoute()
const router = useRouter()

const bvid = computed(() => String(route.query.bvid ?? ''))
const title = computed(() => String(route.query.title ?? ''))
const author = computed(() => String(route.query.author ?? ''))
const cover = computed(() => {
  const value = String(route.query.cover ?? '')
  return value || null
})
const duration = ref(Number(route.query.duration ?? 0) || 0)

const stageEl = ref<HTMLElement | null>(null)
const ready = ref(false)
const error = ref('')
/** 分P 列表（多P 音乐合集视频）；单P 视频为空数组。状态在播放器单例里，切P/自动下一首都能同步。 */
const pages = computed(() => videoPagesState.pages)
const currentCid = computed(() => videoPagesState.currentCid)
const currentIndex = computed(() => {
  if (currentCid.value) {
    const index = pages.value.findIndex(page => page.cid === currentCid.value)
    if (index > -1) return index
  }
  return 0
})

let alive = true

const attachStage = (): void => {
  void nextTick().then(() => {
    if (!alive) return
    mountVideoStage(stageEl.value)
  })
}

const routeCid = (): number => {
  const value = Number(route.query.cid ?? 0)
  return Number.isFinite(value) && value > 0 ? value : 0
}

const openPage = (info: Awaited<ReturnType<typeof getPlayInfo>>, cid: number): void => {
  const page = info.pages.find(item => item.cid === cid) ?? pages.value.find(item => item.cid === cid)
  openVideo({
    bvid: bvid.value,
    cid,
    title: title.value,
    singer: author.value,
    cover: cover.value,
    duration: page?.duration ?? (duration.value || info.duration),
    pages: info.pages,
    streamUrl: info.streamUrl,
    audioUrl: info.audioUrl,
    outWidth: info.outWidth,
    outHeight: info.outHeight,
  })
}

const loadVideo = (requestedCid: number): void => {
  const key = bvid.value
  if (!key) {
    error.value = t('video__load_failed')
    return
  }
  // 同一个视频同一分P还在播（从列表点回同一视频）：直接把元素挂回舞台，不重拉流。
  if (videoIsOpenFor(key, requestedCid)) {
    ready.value = true
    attachStage()
    return
  }
  // 视频期间音乐暂停；底部播放条改由视频接管（见 attachVideoPlayer）。
  pauseMusic()
  void getPlayInfo(key, requestedCid || undefined).then(info => {
    if (!alive) return
    openPage(info, info.cid)
    ready.value = true
    attachStage()
  }).catch((err: unknown) => {
    if (!alive) return
    error.value = err instanceof Error ? err.message : String(err)
  })
}

const handleSelectPage = (index: number): void => {
  const page = pages.value[index]
  if (!page || page.cid === currentCid.value) return
  void selectVideoPage(index)
}

// 切分P（含自动下一首/播放器上一首下一首）后同步路由 cid，底部播放条跳回时能对上当前分P。
watch(currentCid, (cid) => {
  if (!cid) return
  if (routeCid() === cid) return
  void router.replace({ path: '/video/play', query: { ...route.query, cid: String(cid) } })
})

onMounted(() => {
  const requestedCid = routeCid() || (videoIsOpenFor(bvid.value) ? getCurrentVideoCid() : 0)
  loadVideo(requestedCid)
})

onBeforeUnmount(() => {
  alive = false
  // 离开播放页：把 <video> 挪到隐藏容器继续播放（不暂停、不解绑底部播放条）。
  parkVideo()
})

const pad2 = (value: number): string => value < 10 ? `0${value}` : String(value)
const formatDuration = (seconds: number): string => {
  const total = Math.max(0, Math.floor(seconds))
  const s = total % 60
  const m = Math.floor(total / 60) % 60
  const h = Math.floor(total / 3600)
  return h > 0 ? `${h}:${pad2(m)}:${pad2(s)}` : `${m}:${pad2(s)}`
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
  flex-flow: row nowrap;
  align-items: center;
  gap: 16px;
  padding: 20px 24px 16px 32px;
}

.info {
  flex: 1 1 0;
  min-width: 0;
}

.name {
  font-size: 18px;
  font-weight: 600;
  line-height: 26px;
  color: var(--color-search-row-font);
  .mixin-ellipsis-1();
}

.author {
  margin-top: 2px;
  font-size: 13px;
  line-height: 18px;
  color: var(--color-search-muted);
  .mixin-ellipsis-1();
}

.body {
  flex: auto;
  min-height: 0;
  display: flex;
  flex-flow: row nowrap;
  gap: 16px;
  padding: 0 32px 20px 32px;
}

.stage {
  position: relative;
  flex: auto;
  min-width: 0;
  min-height: 0;
  background-color: #000;
  border-radius: 8px;
  overflow: hidden;
}

.videoHost {
  position: absolute;
  left: 0;
  top: 0;
  width: 100%;
  height: 100%;
}

.tip {
  position: absolute;
  left: 0;
  right: 0;
  top: 50%;
  transform: translateY(-50%);
  text-align: center;
  font-size: 14px;
  color: #ccc;
}

.navPanel {
  flex: none;
  width: 180px;
  min-height: 0;
  display: flex;
  flex-flow: column nowrap;
  background-color: var(--color-primary-background);
  border-radius: 8px;
  overflow: hidden;
}

.navHeader {
  flex: none;
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  justify-content: space-between;
  padding: 12px 14px;
  border-bottom: 1px solid var(--color-primary-background-hover);
}

.navTitle {
  font-size: 14px;
  font-weight: 600;
  color: var(--color-search-row-font);
}

.navCount {
  font-size: 12px;
  color: var(--color-search-muted);
}

.navList {
  flex: auto;
  min-height: 0;
  padding: 6px;
}

.navItem {
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
  border-radius: 6px;
  cursor: pointer;
  transition: background-color .2s ease, color .2s ease;
  color: var(--color-search-row-font);

  &:hover {
    background-color: var(--color-primary-background-hover);
  }
}

.navItemActive {
  color: var(--color-primary);
  background-color: var(--color-primary-background-hover);
}

.navItemTitle {
  flex: 1 1 0;
  min-width: 0;
  font-size: 13px;
  line-height: 18px;
  .mixin-ellipsis-1();
}

.navItemDuration {
  flex: none;
  font-size: 12px;
  color: var(--color-search-muted);
}
</style>
