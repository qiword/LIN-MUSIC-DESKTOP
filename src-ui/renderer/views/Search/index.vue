<template>
  <div :class="$style.container">
    <div :class="$style.header">
      <h1 v-if="searchText" :class="$style.title">{{ $t('search__title', { name: searchText }) }}</h1>
      <ul :class="$style.tabs">
        <li
          v-for="item in searchTypes"
          :key="item.id"
          :class="[$style.tab, { [$style.tabActive]: searchType == item.id }]"
          role="tab"
          :aria-selected="searchType == item.id"
          ignore-tip
          @click="handleTypeChange(item.id)"
        >
          <span>{{ item.label }}</span>
        </li>
      </ul>
    </div>
    <div :class="$style.main">
      <song-list-list v-if="searchType == 'songlist'" v-show="searchText" :page="page" :source-id="source" />
      <music-list v-else v-show="searchText" :page="page" :source-id="source" />
      <blank-view :visible="!searchText" :source="source" />
    </div>
  </div>
</template>

<script>
import { useRoute, useRouter } from '@common/utils/vueRouter'
import { searchText, searchSource } from '@renderer/store/search/state'
import { getSearchSetting, setSearchSetting } from '@renderer/utils/data'

import MusicList from './MusicList/index.vue'
import SongListList from './SongListList/index.vue'
import BlankView from './components/BlankView.vue'
import { computed, ref } from '@common/utils/vueTools'

const source = searchSource
const searchType = ref(null)
const page = ref(1)

const verifyQueryParams = async(to, from, next) => {
  let _source = to.query.source
  let _type = to.query.type
  let _page = to.query.page

  if (_source == null || _type == null) {
    const setting = await getSearchSetting()
    _source ??= setting.source
    _type ??= setting.type

    next({
      path: to.path,
      query: { ...to.query, source: _source, type: _type, page: _page },
    })
    return
  }
  source.value = _source
  searchType.value = _type

  if (_page) page.value = parseInt(_page)

  if (to.query.text != null) {
    searchText.value = to.query.text
    if (!_page) page.value = 1
  }
  next()
  void setSearchSetting({ source: _source, type: _type })
}

export default {
  components: {
    MusicList,
    SongListList,
    BlankView,
  },
  beforeRouteEnter: verifyQueryParams,
  beforeRouteUpdate: verifyQueryParams,
  setup() {
    const route = useRoute()
    const router = useRouter()

    const searchTypes = computed(() => {
      return [
        { label: window.i18n.t('search__type_music'), id: 'music' },
        { label: window.i18n.t('search__type_songlist'), id: 'songlist' },
      ]
    })
    const handleTypeChange = (type) => {
      if (type == searchType.value) return
      void router.replace({
        path: route.path,
        query: {
          ...route.query,
          type,
          page: 1,
        },
      })
    }


    return {
      searchTypes,
      searchType,
      handleTypeChange,
      page,
      source,
      searchText,
    }
  },
}


</script>

<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.container {
  display: flex;
  flex-flow: column nowrap;
}

.header {
  // padding: 5px 0;
  flex: none;
  display: flex;
  flex-flow: column nowrap;
  padding: 30px 24px 0 32px;
}

.title {
  margin: 0 0 22px 0;
  font-size: 30px;
  font-weight: 600;
  line-height: 42px;
  color: var(--color-search-title);
  .mixin-ellipsis-1();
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

.main {
  position: relative;
  flex: auto;
  // min-height: 0;
}
</style>
