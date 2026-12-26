<template>
  <div :class="$style.container">
    <div :class="$style.header">
      <h1 :class="$style.title">{{ $t('song_list') }}</h1>
      <div :class="$style.toolbar">
        <div :class="$style.left">
          <tag-list :source="source" :tag-id="tagId" :sort-id="sortId" />
          <sort-tab :source="source" :tag-id="tagId" :sort-id="sortId" />
        </div>
        <div :class="$style.right">
          <base-btn :class="$style.btn" outline min @click="visibleOpenSongListModal = true">{{ $t('songlist__import_input_show_btn') }}</base-btn>
          <base-selection :model-value="source" :class="$style.select" :list="sourceList" item-key="id" item-name="name" @update:model-value="handleToggleSource" />
        </div>
      </div>
    </div>
    <list-view :source="source" :tag-id="tagId" :sort-id="sortId" :page="page" />
    <open-list-modal v-model="visibleOpenSongListModal" :source-list="sourceList" />
  </div>
</template>

<script lang="ts">
import { computed, ref } from '@common/utils/vueTools'
import { getSongListSetting, setSongListSetting } from '@renderer/utils/data'
import TagList from './components/TagList.vue'
import SortTab from './components/SortTab.vue'
import OpenListModal from './components/OpenListModal.vue'
import ListView from './ListView.vue'
import { sources, listInfo, isVisibleListDetail } from '@renderer/store/songList/state'
import { sourceNames } from '@renderer/store'
import { useRoute, useRouter } from '@common/utils/vueRouter'

const source = ref<LX.OnlineSource>('kw')
const tagId = ref<string>('')
const sortId = ref<string>('')
const page = ref<number>(1)


interface Query {
  source?: string
  tagId?: string
  sortId?: string
  page?: string
}

const verifyQueryParams = async function(this: any, to: { query: Query, path: string }, from: any, next: (route?: { path: string, query: Query }) => void) {
  let _source = to.query.source
  let _tagId = to.query.tagId
  let _sortId = to.query.sortId
  let _page: string | undefined = to.query.page

  if (isVisibleListDetail.value) {
    next({ path: '/songList/detail', query: {} })
    return
  } else if (_source == null) {
    if (listInfo.key) {
      _source = listInfo.source
      _tagId = listInfo.tagId
      _sortId = listInfo.sortId
      _page = listInfo.page.toString()
    } else {
      const setting = await getSongListSetting()
      _source = setting.source
      _tagId = setting.tagId
      _sortId = setting.sortId
      _page = '1'
    }

    next({
      path: to.path,
      query: { ...to.query, source: _source, tagId: _tagId, sortId: _sortId, page: _page },
    })
    return
  }
  next()
  source.value = _source as LX.OnlineSource
  tagId.value = _tagId ?? ''
  sortId.value = _sortId ?? ''
  page.value = _page ? parseInt(_page) : 1
  void setSongListSetting({ source: _source, tagId: _tagId, sortId: _sortId })
}


export default {
  components: {
    TagList,
    SortTab,
    ListView,
    OpenListModal,
  },
  beforeRouteEnter: verifyQueryParams,
  beforeRouteUpdate: verifyQueryParams,
  setup() {
    const visibleOpenSongListModal = ref(false)

    const sourceList = computed(() => {
      return sources.map(s => ({ id: s, name: sourceNames.value[s] }))
    })
    const router = useRouter()
    const route = useRoute()
    const handleToggleSource = (id: LX.OnlineSource) => {
      if (id == source.value) return
      void router.replace({
        path: route.path,
        query: {
          source: id,
          tagId: '',
        },
      })
    }

    return {
      source,
      tagId,
      sortId,
      page,
      sourceList,
      handleToggleSource,
      visibleOpenSongListModal,
    }
  },
}
</script>

<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.container {
  height: 100%;
  display: flex;
  flex-flow: column nowrap;
  position: relative;
  box-sizing: border-box;
  padding: 28px 28px 0 32px;
}
.header {
  flex: none;
  width: 100%;
  display: flex;
  flex-flow: column nowrap;
  padding-bottom: 10px;
}
.title {
  margin: 0 0 20px 0;
  font-size: 34px;
  font-weight: 700;
  line-height: 44px;
  color: var(--color-search-row-font);
}
.toolbar {
  display: flex;
  flex-flow: row nowrap;
  align-items: flex-end;
  gap: 20px;
}
.left {
  flex: auto;
  min-width: 0;
  display: flex;
  flex-flow: row nowrap;
  align-items: flex-end;
  gap: 28px;
}
.right {
  flex: none;
  display: flex;
  flex-flow: row nowrap;
  align-items: flex-end;
  gap: 20px;
}

// 字体风格对齐左侧 tabs（18px / 500 / tabs 同色系）
.btn {
  color: var(--color-search-row-font);
  background: none !important;
  font-size: 18px;
  font-weight: 500;
  line-height: 26px;
  padding: 0 0 12px 0 !important;
  transition: color @transition-fast;
  &:hover {
    color: var(--color-primary);
  }
}


.select {
  font-size: 18px;
  width: auto;
  flex: none;
  padding: 0;

  &:hover {
    :global(.icon) {
      opacity: 1;
    }
  }


  :global {
    .label-content {
      background-color: transparent !important;
      transition: color @transition-fast;
      color: var(--color-search-row-font);
      height: auto;
      line-height: 26px;
      font-size: 18px;
      font-weight: 500;
      padding: 0 0 12px 0;
      border-radius: 0;
      &:hover {
        color: var(--color-primary);
        .icon {
          opacity: 1;
        }
      }
    }
    .icon {
      display: inline-flex;
      align-items: center;
      svg {
        width: .8em;
        height: .8em;
        color: var(--color-search-muted);
      }
    }

    .selection-list {
      max-height: 500px;
      box-shadow: 0 1px 4px 0 rgba(0,0,0,.2);
      li {
        // background-color: var(--color-main-background);
        text-align: center;
        line-height: 38px;
        font-size: 13px;
        &:hover {
          background-color: var(--color-button-background-hover);
        }
        &:active {
          background-color: var(--color-button-background-active);
        }
      }
    }
  }
}

</style>
