<template>
  <div :class="$style.controlBtn">
    <!-- <common-volume-bar /> -->
    <button
      :class="[$style.titleBtn, { [$style.favoriteActive]: isFavorite }]"
      :aria-label="isFavorite ? $t('player__unfavorite') : $t('player__favorite')"
      data-player-favorite
      @click="handleToggleFavorite"
      @contextmenu.prevent="addMusicTo"
    >
      <svg v-if="isFavorite" version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" viewBox="0 0 24 24" width="85%" preserveAspectRatio="xMidYMid meet">
        <use xlink:href="#icon-love-solid" />
      </svg>
      <svg v-else version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" viewBox="0 0 444.87 391.18" width="85%" preserveAspectRatio="xMidYMid meet">
        <use xlink:href="#icon-love" />
      </svg>
    </button>
    <button :class="$style.titleBtn" :aria-label="toggleDesktopLyricBtnTitle" @click="toggleDesktopLyric" @contextmenu="toggleLockDesktopLyric">
      <svg v-show="appSetting['desktopLyric.enable']" version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" height="100%" viewBox="0 0 512 512" space="preserve">
        <use xlink:href="#icon-desktop-lyric-on" />
      </svg>
      <svg v-show="!appSetting['desktopLyric.enable']" version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" height="100%" viewBox="0 0 512 512" space="preserve">
        <use xlink:href="#icon-desktop-lyric-off" />
      </svg>
    </button>
    <common-volume-btn />
    <common-toggle-play-mode-btn />
    <common-list-add-modal v-model:show="isShowAddMusicTo" :music-info="playMusicInfo.musicInfo" />
  </div>
</template>

<script>
import { computed, ref, watch } from '@common/utils/vueTools'
import useToggleDesktopLyric from '@renderer/utils/compositions/useToggleDesktopLyric'
import { musicInfo, playMusicInfo } from '@renderer/store/player/state'
import { appSetting } from '@renderer/store/setting'
import { getListMusics } from '@renderer/store/list/action'
import { loveList } from '@renderer/store/list/state'
import { collectMusic, uncollectMusic } from '@renderer/core/player'
import { videoPlayerState } from '@renderer/core/video/player'
import { isVideoFavorite } from '@renderer/core/video/favorites'

export default {
  setup() {
    const isShowAddMusicTo = ref(false)
    const {
      toggleDesktopLyricBtnTitle,
      toggleDesktopLyric,
      toggleLockDesktopLyric,
    } = useToggleDesktopLyric()
    const addMusicTo = () => {
      if (videoPlayerState.active || !musicInfo.id) return
      isShowAddMusicTo.value = true
    }

    // 我的收藏列表内的歌曲 id（用于显示收藏状态）
    const lovedIds = ref(new Set())
    const loadLovedIds = async() => {
      try {
        const list = await getListMusics(loveList.id)
        lovedIds.value = new Set(list.map(item => item.id))
      } catch (err) {
        console.error(err)
      }
    }
    watch(() => playMusicInfo.musicInfo?.id, () => {
      void loadLovedIds()
    }, { immediate: true })
    watch(() => musicInfo.id, (id) => {
      if (id !== 'video') void loadLovedIds()
    })
    const isFavorite = computed(() => {
      if (videoPlayerState.active) return isVideoFavorite(videoPlayerState.bvid)
      const id = playMusicInfo.musicInfo?.id
      return id != null && lovedIds.value.has(id)
    })
    const handleToggleFavorite = async() => {
      if (isFavorite.value) await uncollectMusic()
      else await collectMusic()
      await loadLovedIds()
    }

    return {
      appSetting,
      isShowAddMusicTo,
      toggleDesktopLyricBtnTitle,
      toggleDesktopLyric,
      toggleLockDesktopLyric,
      addMusicTo,
      playMusicInfo,
      isFavorite,
      handleToggleFavorite,
    }
  },
}
</script>

<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.controlBtn {
  padding-left: 20px;
  padding-right: 10px;
  flex: none;
  display: flex;
  flex-flow: row nowrap;
  gap: 10px;

  button {
    color: var(--color-primary);
  }
}

.titleBtn {
  flex: none;
  height: 100%;
  width: 24px;
  transition: @transition-fast;
  transition-property: color, opacity;
  // color: var(--color-button-font);
  display: flex;
  flex-flow: column nowrap;
  justify-content: center;
  align-items: center;
  background-color: transparent;
  border: none;
  width: 24px;
  padding: 0;

  opacity: 1;
  cursor: pointer;

  svg {
    filter: drop-shadow(0 0 1px rgba(0, 0, 0, 0.2));
  }
  &:hover {
    color: var(--color-primary-dark-100);
  }
  &:active {
    color: var(--color-primary-dark-200);
  }

  &.favoriteActive {
    color: var(--color-primary);
    opacity: 1;
  }
}


</style>
