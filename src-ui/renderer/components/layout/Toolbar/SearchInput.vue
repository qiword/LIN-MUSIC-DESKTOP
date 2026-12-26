<template>
  <material-search-input
    v-model="searchText"
    :list="tipList"
    :visible-list="visibleList"
    :source-list="sourceList"
    :source="source"
    @event="handleEvent"
    @source-change="handleSourceChange"
  />
</template>

<script>
import music from '@renderer/utils/musicSdk'
import { debounce } from '@common/utils'
import {
  ref,
  computed,
  watch,
  nextTick,
} from '@common/utils/vueTools'
import { useRouter, useRoute } from '@common/utils/vueRouter'
import { appSetting } from '@renderer/store/setting'
import { sourceNames } from '@renderer/store'
import { searchText as _searchText, searchSource } from '@renderer/store/search/state'
import { sources as _sources } from '@renderer/store/search/music'
import { setSearchText } from '@renderer/store/search/action'
import { getSearchSetting, setSearchSetting } from '@renderer/utils/data'
import {
  VIDEO_SEARCH_LABEL,
  VIDEO_SEARCH_SOURCE,
  requestVideoSearch,
  videoSearchSource,
} from '@renderer/core/video/search'

export default {
  setup() {
    const searchText = ref('')
    const visibleList = ref(false)
    const tipList = ref([])
    let isFocused = false
    let prevTempSearchSource = ''
    // 音乐搜索页选了 B 站源但尚未提交搜索：只切换显示，按下搜索才跳视频页。
    const pickVideoSearch = ref(false)

    const route = useRoute()
    const router = useRouter()

    const isVideoRoute = computed(() => route.path === '/video' || route.path === '/video/play')
    const source = computed(() => {
      if (isVideoRoute.value) return videoSearchSource.value
      if (pickVideoSearch.value) return VIDEO_SEARCH_SOURCE
      return searchSource.value
    })
    const sourceList = computed(() => {
      const list = _sources.map(id => ({
        id,
        label: sourceNames.value[id],
      }))
      // 视频页与音乐搜索页都提供 B 站选项（视频搜索）。
      if (isVideoRoute.value || route.path === '/search') list.unshift({ id: VIDEO_SEARCH_SOURCE, label: VIDEO_SEARCH_LABEL })
      return list
    })
    const handleSourceChange = (id) => {
      if (isVideoRoute.value) {
        if (id === videoSearchSource.value) return
        videoSearchSource.value = id
        // 切到音乐源：同步音乐搜索源，提交后走 /search 对应搜索。
        if (id !== VIDEO_SEARCH_SOURCE) {
          searchSource.value = id
          void setSearchSetting({ source: id, temp_source: id })
        }
        return
      }
      // 音乐搜索页选 B 站：只切换搜索源显示，按下搜索时才跳转到视频界面搜索。
      if (id === VIDEO_SEARCH_SOURCE) {
        pickVideoSearch.value = true
        videoSearchSource.value = VIDEO_SEARCH_SOURCE
        return
      }
      if (pickVideoSearch.value) {
        pickVideoSearch.value = false
        if (id === searchSource.value) return
      }
      if (id == searchSource.value) return
      searchSource.value = id
      void setSearchSetting({ source: id, temp_source: id })
      if (route.path == '/search') {
        void router.replace({
          path: route.path,
          query: {
            ...route.query,
            source: id,
            page: 1,
          },
        })
      }
    }

    // 进入视频页时搜索源默认 B 站（离开后仍用音乐源）；离开音乐搜索页时清掉未提交的 B 站选择。
    watch(() => route.path, (newPath, oldPath) => {
      const wasVideo = oldPath === '/video' || oldPath === '/video/play'
      const nowVideo = newPath === '/video' || newPath === '/video/play'
      if (nowVideo && !wasVideo) videoSearchSource.value = VIDEO_SEARCH_SOURCE
      if (newPath !== '/search') pickVideoSearch.value = false
    }, { immediate: true })

    watch(() => route.name, (newValue, oldValue) => {
      if (oldValue == 'Search' && newValue != 'SongListDetail') {
        setTimeout(() => {
          if (appSetting['odc.isAutoClearSearchInput'] && searchText.value) searchText.value = ''
          if (appSetting['odc.isAutoClearSearchList']) setSearchText('')
        })
      }
    })

    watch(_searchText, (newValue, oldValue) => {
      searchText.value = newValue
      if (newValue !== searchText.value) searchText.value = newValue
    })
    watch(searchText, () => {
      handleTipSearch()
    })


    const tipSearch = debounce(async() => {
      // 选了 B 站源：不拉音乐联想词。
      if (source.value === VIDEO_SEARCH_SOURCE) {
        tipList.value = []
        return
      }
      if (searchText.value === '' && prevTempSearchSource) {
        tipList.value = []
        music[prevTempSearchSource].tipSearch.cancelTipSearch()
        return
      }
      const { temp_source } = await getSearchSetting()
      prevTempSearchSource ||= temp_source
      music[prevTempSearchSource].tipSearch.search(searchText.value).then(list => {
        tipList.value = list
      }).catch(() => {})
    }, 50)

    const handleTipSearch = () => {
      if (!visibleList.value && isFocused) visibleList.value = true
      tipSearch()
    }

    const handleSearch = () => {
      visibleList.value &&= false
      // 选了 B 站源：提交时跳转到视频界面用视频搜索；切到音乐源则走下面的音乐搜索。
      if (source.value === VIDEO_SEARCH_SOURCE) {
        const text = searchText.value.trim()
        if (text) requestVideoSearch(text)
        pickVideoSearch.value = false
        if (route.path !== '/video') {
          void router.push({ path: '/video' })
        }
        return
      }
      if (!searchText.value && route.path != '/search') {
        setSearchText('')
        return
      }
      setTimeout(() => {
        router.push({
          path: '/search',
          query: {
            text: searchText.value,
          },
        }).catch(_ => _)
      }, searchText.value ? 200 : 0)
    }

    const handleEvent = ({ action, data }) => {
      switch (action) {
        case 'focus':
          isFocused = true
          visibleList.value ||= true
          if (searchText.value) handleTipSearch()
          break
        case 'blur':
          isFocused = false
          setTimeout(() => {
            visibleList.value &&= false
          }, 50)
          break
        case 'submit':
          handleSearch()
          break
        case 'listClick':
          searchText.value = tipList.value[data]
          void nextTick(handleSearch)
      }
    }

    return {
      searchText,
      visibleList,
      tipList,
      source,
      sourceList,
      handleSourceChange,
      handleEvent,
    }
  },
}

</script>
