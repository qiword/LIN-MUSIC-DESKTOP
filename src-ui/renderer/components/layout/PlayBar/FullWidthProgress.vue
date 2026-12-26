<template>
  <div :class="$style.player">
    <div ref="progressEl" :class="$style.progress">
      <common-progress-bar v-if="!isShowPlayerDetail" :class-name="$style.progressBar" :progress="progress" :handle-transition-end="handleTransitionEnd" :is-active-transition="isActiveTransition" />
      <div v-if="!isShowPlayerDetail" :class="$style.progressDot" :style="progressDotStyle" />
    </div>
    <div :class="$style.playerLeft">
      <div :class="$style.picContent" :aria-label="$t('player__pic_tip')" @contextmenu="handleToMusicLocation" @click="showPlayerDetail">
        <img v-if="musicInfo.pic" :src="musicInfo.pic" decoding="async" @error="imgError">
        <div v-else :class="$style.emptyPic">L<span>X</span></div>
      </div>
      <div :class="$style.infoContent">
        <div :class="$style.title" :aria-label="title + $t('copy_tip')" @click="handleCopy(title)">
          {{ title }}
        </div>
        <div :class="$style.status">{{ statusText }}</div>
      </div>
    </div>
    <div :class="$style.playBtnContent">
      <div :class="$style.playBtn" :aria-label="$t('player__prev')" @click="playPrev()">
        <svg viewBox="0 0 24 24" width="100%" height="100%" preserveAspectRatio="xMidYMid meet">
          <path d="M19 20L8 12l11-8v16z" fill="var(--color-font)" />
          <rect x="4" y="4" width="2.5" height="16" fill="var(--color-font)" />
        </svg>
      </div>
      <div :class="[$style.playBtn, $style.playBtnPrimary]" :aria-label="isPlay ? $t('player__pause') : $t('player__play')" @click="togglePlay">
        <svg v-if="isPlay" viewBox="0 0 24 24" width="100%" height="100%" preserveAspectRatio="xMidYMid meet">
          <rect x="6" y="5" width="4" height="14" rx="1" fill="#fff" />
          <rect x="14" y="5" width="4" height="14" rx="1" fill="#fff" />
        </svg>
        <svg v-else viewBox="0 0 24 24" width="100%" height="100%" preserveAspectRatio="xMidYMid meet">
          <path d="M8 5v14l11-7z" fill="#fff" />
        </svg>
      </div>
      <div :class="$style.playBtn" :aria-label="$t('player__next')" @click="playNext()">
        <svg viewBox="0 0 24 24" width="100%" height="100%" preserveAspectRatio="xMidYMid meet">
          <path d="M5 4l11 8-11 8z" fill="var(--color-font)" />
          <rect x="18" y="4" width="2.5" height="16" fill="var(--color-font)" />
        </svg>
      </div>
    </div>
    <div :class="$style.playerRight">
      <!-- <play-progress /> -->
      <control-btns />
      <div :class="$style.timeContent">
        <span>{{ nowPlayTimeStr }}</span>
        <span style="margin: 0 1px;">/</span>
        <span>{{ maxPlayTimeStr }}</span>
      </div>
    </div>
  </div>
</template>

<script>
import { computed, ref, onMounted, onBeforeUnmount } from '@common/utils/vueTools'
import { useRouter } from '@common/utils/vueRouter'
import { clipboardWriteText } from '@common/utils/electron'
import ControlBtns from './ControlBtns.vue'
// import PlayProgress from './PlayProgress'
import usePlayProgress from '@renderer/utils/compositions/usePlayProgress'
// import { lyric } from '@renderer/core/share/lyric'
import {
  statusText,
  musicInfo,
  isShowPlayerDetail,
  isPlay,
  playInfo,
  playMusicInfo,
} from '@renderer/store/player/state'
import {
  setMusicInfo,
  setShowPlayerDetail,
} from '@renderer/store/player/action'
import { appSetting } from '@renderer/store/setting'
import { togglePlay, playNext, playPrev } from '@renderer/core/player'
import { getCurrentVideoRouteQuery, isVideoPlayerActive } from '@renderer/core/video/player'
import { LIST_IDS } from '@common/constants'
import { formatMusicName } from '@renderer/utils'

export default {
  name: 'CorePlayBar',
  components: {
    ControlBtns,
    // PlayProgress,
  },
  setup() {
    const router = useRouter()

    const {
      nowPlayTimeStr,
      maxPlayTimeStr,
      progress,
      isActiveTransition,
      handleTransitionEnd,
    } = usePlayProgress()

    const showPlayerDetail = () => {
      // 视频播放中：点击封面图标跳回视频播放页。
      if (isVideoPlayerActive()) {
        const query = getCurrentVideoRouteQuery()
        if (query) void router.push({ path: '/video/play', query })
        return
      }
      if (!playMusicInfo.musicInfo) return
      setShowPlayerDetail(true)
    }
    const handleCopy = (text) => {
      clipboardWriteText(text)
    }

    const imgError = () => {
      // console.log(e)
      setMusicInfo({ pic: null })
    }

    const handleToMusicLocation = () => {
      const listId = playMusicInfo.listId
      if (!listId || listId == LIST_IDS.DOWNLOAD || !playMusicInfo.musicInfo) return
      if (playInfo.playIndex == -1) return
      void router.push({
        path: '/list',
        query: {
          id: listId,
          scrollIndex: playInfo.playIndex,
        },
      })
    }

    const title = computed(() => {
      return musicInfo.name
        ? formatMusicName(appSetting['download.fileName'], musicInfo.name, musicInfo.singer)
        : ''
    })

    // onBeforeUnmount(() => {
    // window.eventHub.emit(eventPlayerNames.setTogglePlay)
    // })

    // 进度圆点位置用 `transform: translateX(px)` 而不是 `left: %`：
    // 百分比 `left` / 百分比 `transform` 在这套运行时都会走布局平移（触发布局），
    // 而纯 px 的 `transform` 只进合成矩阵（不触发布局）。进度 4Hz 更新时不再重排。
    // 宽度用 ResizeObserver 缓存，只在尺寸变化时读几何（不在每次进度更新时读）。
    const progressEl = ref(null)
    const progressWidth = ref(0)
    let progressResizeObserver = null
    onMounted(() => {
      if (typeof ResizeObserver !== 'function') return
      progressResizeObserver = new ResizeObserver((entries) => {
        const entry = entries[0]
        if (entry) progressWidth.value = entry.contentRect.width
      })
      if (progressEl.value) progressResizeObserver.observe(progressEl.value)
    })
    onBeforeUnmount(() => {
      progressResizeObserver?.disconnect()
      progressResizeObserver = null
    })
    const progressDotStyle = computed(() => {
      return { transform: `translateX(${(progress.value * progressWidth.value).toFixed(2)}px)` }
    })

    return {
      progressEl,
      progressDotStyle,
      musicInfo,
      nowPlayTimeStr,
      maxPlayTimeStr,
      progress,
      isActiveTransition,
      handleTransitionEnd,
      handleCopy,
      imgError,
      statusText,
      title,
      showPlayerDetail,
      isPlay,
      togglePlay,
      playNext,
      playPrev,
      handleToMusicLocation,
      isShowPlayerDetail,
    }
  },
}
</script>


<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.player {
  position: relative;
  height: @height-player;
  // border-top: 1px solid var(--color-primary-alpha-900);
  box-sizing: border-box;
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  contain: strict;
  padding: 8px 6px 6px;
  z-index: 2;
  // box-shadow: 0px 0px 4px rgba(0, 0, 0, 0.1);
  * {
    box-sizing: border-box;
  }

  &:before {
    .mixin-after();
    left: 0;
    top: 0;
    width: 100%;
    height: 100%;
    background-color: var(--color-main-background);
    opacity: .9;
    z-index: -1;
  }
}
.progress {
  position: absolute;
  top: 0;
  left: 0;
  width: 100%;
  padding-bottom: 6px;
  // height: 15px;
  .progressBar {
    height: 4px;
    border-radius: 0;
    background-color: var(--color-primary-light-100-alpha-800);
  }
  // 进度末端圆点（对齐参考播放栏）。
  .progressDot {
    position: absolute;
    // 圆点以进度条（高 4px）中线为基准：10px 高 → top = 2 - 5 = -3。
    // 垂直居中用 px 定位（原来 `top: 2px` + `transform: translateY(-50%)` 的百分比会走布局平移），
    // 水平位移由 JS 的 `transform: translateX(px)` 控制。
    top: -3px;
    left: 0;
    width: 10px;
    height: 10px;
    margin-left: -5px;
    border-radius: 50%;
    background-color: var(--color-primary);
    z-index: 2;
    pointer-events: none;
    box-shadow: 0 0 2px rgba(0, 0, 0, .2);
  }
}

// 三栏布局：左右各 flex:1 对称，播放按钮组居中。
// height:100%：让 `.picContent{height:100%}` 的百分比高度链一路解析到 .player
// 的确定高度（原来 .player 的 flex item 高度 auto，百分比失效会被封面自然尺寸撑高）。
.playerLeft {
  flex: 1 1 0;
  min-width: 0;
  height: 100%;
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  overflow: hidden;
}
.playerRight {
  flex: 1 1 0;
  min-width: 0;
  height: 100%;
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  justify-content: flex-end;
  gap: 10px;
}

.picContent {
  height: 100%;
  aspect-ratio: 1 / 1;

  // color: var(--color-primary);
  // transition: @transition-normal;
  // transition-property: color;
  flex: none;
  opacity: 1;
  transition: opacity @transition-fast;
  // transition-property: opacity;
  display: flex;
  justify-content: center;
  // align-items: center;
  cursor: pointer;

  &:hover {
    opacity: .8;
  }

  // svg {
  //   fill: currentColor;
  // }
  img {
    box-shadow: 0 0 2px rgba(0, 0, 0, 0.3);
    max-width: 100%;
    max-height: 100%;
    transition: @transition-normal;
    transition-property: border-color;
    // border-radius: 50%;
    border-radius: @radius-border;
    // border: 2px solid @color-theme_2-background_1;
  }

  .emptyPic {
    background-color: var(--color-primary-light-900-alpha-200);
    border-radius: @radius-border;
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--color-primary-light-400-alpha-200);
    user-select: none;
    font-size: 20px;
    font-family: Consolas, "Courier New", monospace;

    span {
      padding-left: 3px;
    }
  }
}

.infoContent {
  padding-left: 10px;
  flex: 0 1 auto;
  display: flex;
  flex-flow: column nowrap;
  justify-content: center;
  align-items: flex-start;
  font-size: 13px;
  color: var(--color-font);
  min-width: 0;
  line-height: 1.5;
}

.title {
  max-width: 100%;
  font-size: 12px;
  color: var(--color-font-label);
  .mixin-ellipsis-1();
}
.status {
  padding-top: 3px;
  height: 23px;
  .mixin-ellipsis-1();
  max-width: 100%;
}

.timeContent {
  flex: none;
  color: var(--color-550);
  font-size: 13px;
  padding-left: 10px;
}

.playBtnContent {
  height: 100%;
  flex: 0 0 auto;
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  justify-content: center;
  gap: 18px;
}

.playBtn {
  flex: none;
  height: 52%;
  transition: @transition-fast;
  transition-property: color, opacity;
  color: var(--color-button-font);
  opacity: 1;
  cursor: pointer;

  svg {
    fill: currentColor;
    filter: drop-shadow(0 0 1px rgba(0, 0, 0, 0.2));
  }
  &:hover {
    opacity: 0.8;
  }
  &:active {
    opacity: 0.6;
  }
}

// 中央播放/暂停：绿色实心圆 + 白色图标（对齐参考播放栏）。
.playBtnPrimary {
  width: 46px;
  height: 46px;
  border-radius: 50%;
  background-color: var(--color-primary);
  color: #fff;
  display: flex;
  align-items: center;
  justify-content: center;
  svg {
    height: 60%;
    width: 60%;
    fill: #fff;
    filter: none;
  }
  &:hover {
    opacity: .9;
    background-color: var(--color-primary-dark-100);
  }
}

</style>
