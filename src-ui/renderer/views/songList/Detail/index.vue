<template>
  <div :class="$style.container" style="position:absolute;left:0;top:0;right:0;bottom:0;display:flex;flex-direction:column;overflow:hidden">
    <!-- 歌单详情头：固定不随列表滚动 -->
    <div :class="$style.songListHeader" style="flex:0 0 auto">
      <div
        :class="$style.cover"
        :style="{ backgroundImage: 'url(' + coverUrl + ')' }"
      />
      <div :class="$style.meta">
        <h1 :title="info.name" :class="$style.title">{{ info.name }}</h1>
        <div :class="$style.authorRow">
          <span :class="$style.avatar" :style="{ backgroundImage: 'url(' + coverUrl + ')' }" />
          <span :class="$style.author">{{ info.author }}</span>
          <span v-for="tag in tags" :key="tag" :class="$style.tag">#{{ tag }}</span>
        </div>
        <p :title="info.desc" :class="$style.desc">
          {{ info.desc }}<span v-if="info.desc" :class="$style.descMore"> [详情]</span>
        </p>
        <div :class="$style.actions">
          <button
            :class="$style.playBtn"
            :disabled="!!listDetailInfo.noItemLabel"
            @click="playSongListDetail(listDetailInfo.id, listDetailInfo.source, listDetailInfo.list)"
          >
            <svg viewBox="0 0 24 24" width="16" height="16"><path d="M8 5v14l11-7z" fill="currentColor" /></svg>
            <span>{{ $t('list__play') }}</span>
          </button>
          <button
            :class="$style.collectBtn"
            :disabled="!!listDetailInfo.noItemLabel"
            @click="addSongListDetail(listDetailInfo.id, listDetailInfo.source, listDetailInfo.info.name)"
          >
            <svg viewBox="0 0 24 24" width="16" height="16"><path d="M12 21l-1.5-1.4C5.4 15.4 2 12.3 2 8.5 2 5.4 4.4 3 7.5 3c1.7 0 3.3.8 4.5 2.1C13.2 3.8 14.8 3 16.5 3 19.6 3 22 5.4 22 8.5c0 3.8-3.4 6.9-8.5 11.1L12 21z" fill="none" stroke="currentColor" stroke-width="1.8" /></svg>
            <span>{{ $t('list__collect') }}</span>
          </button>
        </div>
      </div>
    </div>
    <div :class="$style.tabs" style="flex:0 0 auto">
      <button :class="[$style.tab, activeTab === 'songs' ? $style.tabActive : '']" @click="activeTab = 'songs'">
        歌曲 <span v-if="listDetailInfo.total">{{ listDetailInfo.total }}</span>
      </button>
      <button :class="[$style.tab, activeTab === 'comments' ? $style.tabActive : '']" @click="activeTab = 'comments'">
        评论
      </button>
    </div>
    <div :class="$style.listArea" style="flex:1 1 0;min-height:0;position:relative;overflow:hidden;display:flex;flex-direction:column">
      <div :class="$style.list" style="flex:1 1 0;height:0;min-height:0;position:relative;overflow:hidden">
        <material-online-list
          ref="listRef"
          variant="compact"
          :page="listDetailInfo.page"
          :limit="listDetailInfo.limit"
          :total="listDetailInfo.total"
          :list="listDetailInfo.list"
          :no-item="listDetailInfo.noItemLabel"
          check-api-source
          @play-list="handlePlayList"
          @toggle-page="togglePage"
        />
      </div>
      <!-- 评论用覆盖层而非 v-show 切换：隐藏歌曲列表(display:none)会让内部
           绝对定位的虚拟列表几何残留，导致表头/封面错位。覆盖层不碰列表布局。 -->
      <div v-if="activeTab === 'comments'" :class="$style.commentsEmpty">
        <p>{{ $t('no_item') }}</p>
      </div>
    </div>
  </div>
</template>

<script lang="ts">
import { computed, ref, watch } from '@common/utils/vueTools'
import { listDetailInfo } from '@renderer/store/songList/state'
import { setVisibleListDetail } from '@renderer/store/songList/action'
import { useRouter, onBeforeRouteLeave } from '@common/utils/vueRouter'
import { addSongListDetail, playSongListDetail } from './action'
import useList from './useList'
import useKeyBack from './useKeyBack'


const source = ref<LX.OnlineSource>('kw')
const id = ref<string>('')
const page = ref<number>(1)
const picUrl = ref<string>('')
const refresh = ref<boolean>(false)


interface Query {
  source?: string
  id?: string
  page?: string
  picUrl?: string
  refresh?: 'true'
  fromName?: string
}

const verifyQueryParams = async function(this: any, to: { query: Query, path: string }, from: any, next: (route?: { path: string, query: Query }) => void) {
  let _source = to.query.source
  let _id = to.query.id
  let _page: string | undefined = to.query.page
  let _picUrl: string | undefined = to.query.picUrl
  let _refresh: 'true' | undefined = to.query.refresh

  if (_source == null || _id == null) {
    if (listDetailInfo.key) {
      _source = listDetailInfo.source
      _id = listDetailInfo.id
      _page = listDetailInfo.page.toString()
      _picUrl = listDetailInfo.info.img
    } else {
      setVisibleListDetail(false)
      next({ path: '/songList/list', query: {} })
      return
    }

    next({
      path: to.path,
      query: { ...to.query, source: _source, id: _id, page: _page, picUrl: _picUrl, refresh: _refresh },
    })
    return
  }
  next()
  setVisibleListDetail(true)
  source.value = _source as LX.OnlineSource
  id.value = _id
  page.value = _page ? parseInt(_page) : 1
  picUrl.value = _picUrl ?? ''
  refresh.value = _refresh ? _refresh == 'true' : false
  if (to.query.fromName) window.lx.songListInfo.fromName = to.query.fromName
}


export default {
  beforeRouteEnter: verifyQueryParams,
  beforeRouteUpdate: verifyQueryParams,
  setup() {
    const router = useRouter()

    const {
      listRef,
      listDetailInfo,
      getListData,
      handlePlayList,
    } = useList()


    const togglePage = (page: number) => {
      void getListData(source.value, id.value, page, refresh.value)
    }

    const handleBack = () => {
      setVisibleListDetail(false)
      if (window.lx.songListInfo.fromName) void router.replace({ name: window.lx.songListInfo.fromName })
      else router.back()
    }

    useKeyBack(handleBack)

    // 通过标题栏前进/后退或浏览器历史离开详情时，不会走 handleBack，
    // isVisibleListDetail 会残留 true，导致返回歌单列表时列表页守卫把它
    // 重定向回 detail（表现为「打开歌单后不能后退」）。在路由离开时统一重置。
    onBeforeRouteLeave(() => {
      setVisibleListDetail(false)
    })

    watch([source, id, page, refresh], async([_source, _id, _page, _refresh]) => {
      if (!_source || !_id) return router.replace({ path: '/songList/list' })
      // console.log(_source, _id, _page, _refresh, picUrl.value)
      // source.value = _source
      // id.value = _id
      // refresh.value = _refresh
      // page.value = _page ?? 1
      void getListData(_source, _id, _page, _refresh)
    }, {
      immediate: true,
    })

    // 封面地址：路由传入优先，回退到详情接口返回的图片。
    const coverUrl = ref<string>('')
    const activeTab = ref<'songs' | 'comments'>('songs')
    watch(
      () => picUrl.value ?? listDetailInfo.info.img ?? '',
      (url) => { coverUrl.value = url ?? '' },
      { immediate: true },
    )
    // 简介里的 #标签（酷我在 desc 中常带 "#开车 #流行 #背景音乐"）。
    const tags = ref<string[]>([])
    watch(
      () => listDetailInfo.info.desc ?? '',
      (desc) => {
        const found = (desc.match(/#([^#\s]+)/g) ?? []).map((s) => s.slice(1).trim())
        tags.value = found.slice(0, 3)
      },
      { immediate: true },
    )
    // 简介正文：去掉行内标签，避免正文与标签重复。
    // 用 computed 生成普通对象（Proxy 包装 reactive 会破坏模板的响应式读取）。
    const info = computed(() => {
      const src = listDetailInfo.info
      const desc = typeof src.desc === 'string' ? src.desc.replace(/#([^#\s]+)/g, '').trim() : src.desc
      return {
        name: src.name ?? '',
        img: src.img ?? '',
        desc,
        author: src.author ?? '',
        play_count: src.play_count ?? '',
      }
    })

    return {
      source,
      id,
      page,
      picUrl,
      coverUrl,
      activeTab,
      tags,
      info,
      listDetailInfo,
      listRef,
      togglePage,
      addSongListDetail,
      playSongListDetail,
      handlePlayList,
      handleBack,
    }
  },
}
</script>

<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.container {
  // 用绝对定位占满父容器（与搜索界面一致）：height:100% 在自渲染下
  // 会沿 flex 祖先链传递失败，导致内容溢出到 body 让整页滚动。
  position: absolute;
  left: 0;
  top: 0;
  right: 0;
  bottom: 0;
  display: flex;
  flex-flow: column nowrap;
  overflow: hidden;
}

// 详情头：封面 + 元信息 + 按钮。
.songListHeader {
  flex: none;
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  padding: 22px 40px 14px;
  gap: 24px;
}
.cover {
  flex: none;
  width: 144px;
  height: 144px;
  border-radius: 8px;
  background-position: center;
  background-size: cover;
  background-repeat: no-repeat;
  background-color: var(--color-search-row-hover);
  box-shadow: 0 2px 12px rgba(0, 0, 0, .12);
}
.meta {
  flex: auto;
  min-width: 0;
  display: flex;
  flex-flow: column nowrap;
}
.title {
  .mixin-ellipsis-2();
  font-size: 26px;
  font-weight: 700;
  line-height: 1.2;
  color: var(--color-font);
  margin: 0 0 8px;
}
.authorRow {
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  gap: 8px;
  margin-bottom: 8px;
  min-width: 0;
}
.avatar {
  flex: none;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background-position: center;
  background-size: cover;
  background-color: var(--color-search-row-hover);
}
.author {
  flex: none;
  font-size: 13px;
  font-weight: 600;
  color: var(--color-font);
}
.tag {
  flex: none;
  font-size: 13px;
  color: var(--color-font-label);
}
.desc {
  .mixin-ellipsis-2();
  font-size: 13px;
  line-height: 1.4;
  color: var(--color-font-label);
  margin: 0 0 10px;
}
.descMore {
  color: var(--color-font);
}
.actions {
  display: flex;
  flex-flow: row nowrap;
  gap: 10px;
}
.playBtn,
.collectBtn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  height: 32px;
  padding: 0 22px;
  border: none;
  border-radius: 16px;
  font-size: 13px;
  cursor: pointer;
  transition: opacity .2s ease, background-color .2s ease;
  &:disabled {
    cursor: default;
    opacity: .6;
  }
  &:hover:not(:disabled) {
    opacity: .85;
  }
}
.playBtn {
  background-color: var(--color-primary);
  color: #fff;
}
.collectBtn {
  background-color: var(--color-search-row-hover);
  color: var(--color-font);
}
// 歌曲 / 评论 Tab。
.tabs {
  flex: none;
  display: flex;
  flex-flow: row nowrap;
  gap: 32px;
  padding: 0 40px;
  border-bottom: 1px solid var(--color-search-row-hover);
}
.tab {
  position: relative;
  padding: 12px 0 14px;
  border: none;
  background: none;
  font-size: 15px;
  color: var(--color-font-label);
  cursor: pointer;
}
.tabActive {
  color: var(--color-primary);
  font-weight: 600;
  &::after {
    content: '';
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 3px;
    border-radius: 2px;
    background-color: var(--color-primary);
  }
}

.listArea {
  position: relative;
  display: flex;
  flex-flow: column nowrap;
  flex: 1 1 auto;
  min-height: 0;
  overflow: hidden;
}

.list {
  position: relative;
  width: 100%;
  // 固定高度由 flex 分配（height:0 + flex:1 1 0），不要 min-height 或 auto，
  // 否则会被虚拟列表的 5000px 内容撑开，导致 .scroll 的 height:100% 解析成
  // 内容高度、overflow-y:auto 失效，整页跟着滚。
  height: 0;
  min-height: 0;
  flex: 1 1 0;
  overflow: hidden;
}

.commentsEmpty {
  position: absolute;
  left: 0;
  right: 0;
  top: 0;
  bottom: 0;
  z-index: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  // 必须用不透明背景：--color-main-background 是 rgba(255,255,255,0.9)，
  // 半透明会透出下面的歌曲列表，看起来像「图标和文字错位」。
  background-color: #fff;
  color: var(--color-font-label);
  font-size: 14px;
}
</style>

